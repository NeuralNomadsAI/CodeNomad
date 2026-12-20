use super::*;
use crate::files::detached;
use rune::WindowHandle;
use std::sync::Arc;

fn ready_window() -> WindowHandle {
    let handle = WindowHandle::new("document-reader");
    handle.bind_callback(Arc::new(|_| {}), 0);
    handle.set_ready(true);
    handle
}

#[test]
fn floating_editor_keeps_dirty_text_selection_and_chat_draft_on_return() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut main = shell_runtime(http.ui(Store::default(), "floating-editor"));
        open(&mut main, &http, "main.rs", "YWJjZA==").await;
        main.update(|s, _| {
            s.preview.window = Some(ready_window());
            s.document_window.handle = Some(ready_window());
            s.draft = rune::TextEdit::new("chat draft");
            let ui = s.files.as_mut().unwrap();
            let scope = ui.document.scope();
            ui.document.input(scope).set_selection(0, 4);
            ui.document.input(scope).insert("unsaved");
            ui.document.changed(scope);
            ui.document.input(scope).set_selection(1, 4);
        });
        main.frame(0.02);
        click(&mut main, "file-detach");
        assert!(!crate::files::has_preview(&main.state));
        assert!(main.find("composer").is_some());
        let state = std::mem::replace(&mut main.state, crate::init());
        let mut floating =
            Runtime::new(state, detached::content, (800., 600.), Env::new(false, 1.));
        for _ in 0..5 {
            floating.frame(0.02);
        }
        assert!(floating.find("file-editor").is_some());
        floating.update(|s, tx| {
            assert_eq!(
                detached::close_request(s, tx),
                rune_theme_codenomad::shell::CloseResponse::Close
            );
            detached::closed(s, tx);
        });
        std::mem::swap(&mut main.state, &mut floating.state);
        main.update(|_, tx| tx.instant());
        main.frame(0.02);
        assert!(crate::files::has_preview(&main.state));
        let ui = main.state.files.as_ref().unwrap();
        assert_eq!(ui.document.edit().text, "unsaved");
        assert_eq!(ui.document.edit().selected(), "nsa");
        assert!(ui.document.dirty());
        assert!(!ui.document.pending());
        assert_eq!(main.state.draft.text, "chat draft");
        http.quiet().await;
    });
}

#[test]
fn rendered_selection_survives_the_detach_button_and_redock() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut main = shell_runtime(http.ui(Store::default(), "floating-selection"));
        main.update(|s, _| {
            s.preview.window = Some(ready_window());
            s.document_window.handle = Some(ready_window());
        });
        open(
            &mut main,
            &http,
            "doc.md",
            &STANDARD.encode("Select this paragraph"),
        )
        .await;
        let path = main
            .elements()
            .into_iter()
            .find(|el| {
                el.path.contains("file-rendered-scroll/")
                    && el.text.as_deref() == Some("Select this paragraph")
            })
            .expect("rendered paragraph")
            .path;
        main.update(|_, tx| tx.select_text(path, 7..11));
        main.frame(0.02);
        click(&mut main, "file-detach");
        let state = std::mem::replace(&mut main.state, crate::init());
        let mut floating =
            Runtime::new(state, detached::content, (800., 600.), Env::new(false, 1.));
        let check = |rt: &mut Runtime<State>| {
            for _ in 0..6 {
                rt.frame(0.02);
            }
            rt.update(|_, tx| {
                let selection = tx.text_selection().expect("selected paragraph");
                assert_eq!(
                    selection
                        .texts()
                        .iter()
                        .find(|t| t.is_selected())
                        .unwrap()
                        .range(),
                    7..11
                );
            });
        };
        check(&mut floating);
        click(&mut floating, "file-detach");
        std::mem::swap(&mut main.state, &mut floating.state);
        main.update(|_, tx| tx.instant());
        check(&mut main);
        http.quiet().await;
    });
}

#[test]
fn floating_reader_follows_its_project_tab_and_keeps_rendered_position() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = shell_runtime(http.ui(Store::default(), "floating-scroll"));
        rt.update(|s, _| {
            s.workspace.as_mut().unwrap().mark_ready();
            s.preview.window = Some(ready_window());
            s.document_window.handle = Some(ready_window());
        });
        let body = STANDARD.encode("A paragraph.\n\n".repeat(180));
        open(&mut rt, &http, "doc.md", &body).await;
        rt.update(|_, tx| tx.scroll_to_y("file-rendered-scroll", 350.0));
        for _ in 0..30 {
            rt.frame(0.02);
        }
        click(&mut rt, "file-detach");
        assert!(rt.state.files.as_ref().unwrap().detached);
        rt.update(|s, tx| {
            crate::workspace::new_tab(s, tx);
            detached::sync(s, tx);
        });
        assert!(rt.state.files.is_none());
        let other = http::Http::new().await;
        let mut files = other.ui(Store::default(), "other-tab");
        files.set_shell_managed(true);
        rt.update(|s, tx| {
            let project = crate::catalog::Project {
                id: other.backend.workspace.clone(),
                path: "/other".into(),
                temporary: false,
            };
            s.screen.launcher_mut().unwrap().project = Some(project.clone());
            crate::workspace::opened(s, &project);
            crate::workspace::bound(s, &other.backend);
            s.files = Some(files);
            s.phase = crate::Phase::Ready;
            s.show_chat();
            detached::sync(s, tx);
        });
        open(&mut rt, &other, "other.rs", "YWJjZA==").await;
        assert!(crate::files::has_preview(&rt.state));
        rt.update(|s, tx| {
            crate::workspace::select_index(s, 0, tx);
            detached::sync(s, tx);
        });
        rt.update_if(|s, _| s.files.as_mut().unwrap().poll(20.0));
        http.request("GET", "doc.md")
            .await
            .preview("doc.md", &body, Some("v2"))
            .await;
        settle(&mut rt).await;
        let ui = rt.state.files.as_ref().unwrap();
        assert!(ui.detached);
        assert_eq!(ui.reader.target().unwrap().path, "doc.md");
        assert_eq!(ui.presentation.rendered_scroll.scroll_y(), 350.0);
        rt.update(detached::closed);
        for _ in 0..10 {
            rt.frame(0.02);
        }
        assert!(crate::files::has_preview(&rt.state));
        let ui = rt.state.files.as_ref().unwrap();
        assert_eq!(ui.presentation.rendered_scroll.scroll_y(), 350.0);
    });
}

#[test]
fn two_tabs_in_one_project_save_only_the_returned_editors_file() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let store = Store::default();
        let mut rt = shell_runtime(http.ui(store.clone(), "first"));
        rt.update(|s, _| {
            s.workspace.as_mut().unwrap().mark_ready();
            s.preview.window = Some(ready_window());
            s.document_window.handle = Some(ready_window());
        });
        open(&mut rt, &http, "first.rs", "YWJjZA==").await;
        let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();
        rt.update(|s, _| {
            let ui = s.files.as_mut().unwrap();
            let scope = ui.document.scope();
            let edit = ui.document.input(scope);
            edit.set_selection(0, 4);
            edit.insert("changed");
            ui.document.changed(scope);
        });
        rt.frame(0.02);
        click(&mut rt, "file-detach");
        let mut second = http.ui(store, "second");
        second.set_shell_managed(true);
        rt.update(|s, tx| {
            crate::workspace::new_tab(s, tx);
            s.screen.launcher_mut().unwrap().project = Some(project.clone());
            crate::workspace::opened(s, &project);
            crate::workspace::bound(s, &http.backend);
            s.files = Some(second);
            s.phase = crate::Phase::Ready;
            s.show_chat();
            detached::sync(s, tx);
        });
        open(&mut rt, &http, "second.rs", "YQ==").await;
        assert!(crate::files::has_preview(&rt.state));
        assert_eq!(rt.state.files.as_ref().unwrap().document.edit().text, "a");
        rt.update(|s, tx| {
            crate::workspace::select_index(s, 0, tx);
            detached::sync(s, tx);
        });
        rt.update_if(|s, _| s.files.as_mut().unwrap().poll(20.0));
        http.request("GET", "first.rs")
            .await
            .preview("first.rs", "YWJjZA==", Some("v1"))
            .await;
        settle(&mut rt).await;
        let ui = rt.state.files.as_ref().unwrap();
        assert!(ui.detached && ui.document.dirty());
        assert_eq!(ui.document.edit().text, "changed");
        rt.update(detached::redock);
        settle(&mut rt).await;
        http.quiet().await;
        click(&mut rt, "file-save");
        rt.update_if(|s, _| s.files.as_mut().unwrap().poll(20.0));
        http.request("GET", "first.rs")
            .await
            .preview("first.rs", "YWJjZA==", Some("v1"))
            .await;
        settle(&mut rt).await;
        let write = http.request("PUT", "first.rs").await;
        assert_eq!(write.body["expectedVersion"], "v1");
        assert_eq!(write.body["contents"], "changed");
        write.reply(204, serde_json::Value::Null).await;
        http.quiet().await;
    });
}

#[test]
fn late_window_creation_cannot_detach_a_replacement_document() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = shell_runtime(http.ui(Store::default(), "floating-pending"));
        open(&mut rt, &http, "first.rs", "YWJjZA==").await;
        rt.update(|s, _| s.preview.window = Some(ready_window()));
        rt.frame(0.02);
        click(&mut rt, "file-detach");
        assert!(crate::files::has_preview(&rt.state));
        rt.update(|s, tx| {
            let ui = s.files.as_mut().unwrap();
            ui.open("second.rs".into());
            let window = s.document_window.handle.as_ref().unwrap();
            window.bind_callback(Arc::new(|_| {}), 0);
            window.set_ready(true);
            detached::sync(s, tx);
        });
        assert!(crate::files::has_preview(&rt.state));
        let ui = rt.state.files.as_ref().unwrap();
        assert_eq!(ui.reader.target().unwrap().path, "second.rs");
    });
}

#[test]
fn reused_floating_window_remeasures_layout_and_selection_on_redetach_and_tab_return() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut main = shell_runtime(http.ui(Store::default(), "floating-reuse"));
        main.update(|s, _| {
            s.workspace.as_mut().unwrap().mark_ready();
            s.preview.window = Some(ready_window());
            s.document_window.handle = Some(ready_window());
        });
        open(
            &mut main,
            &http,
            "doc.md",
            &STANDARD.encode("Select this paragraph"),
        )
        .await;
        let path = main
            .elements()
            .into_iter()
            .find(|el| {
                el.path.contains("file-rendered-scroll/")
                    && el.text.as_deref() == Some("Select this paragraph")
            })
            .expect("rendered paragraph")
            .path;
        main.update(|_, tx| tx.select_text(path, 7..11));
        main.frame(0.02);

        // First detach into a floating Runtime that stays alive across hide/re-show.
        click(&mut main, "file-detach");
        let state = std::mem::replace(&mut main.state, crate::init());
        let mut floating =
            Runtime::new(state, detached::content, (800., 600.), Env::new(false, 1.));
        let assert_floating_ready = |rt: &mut Runtime<State>, expect_selection: bool| {
            for _ in 0..6 {
                rt.frame(0.02);
            }
            assert!(
                rt.state.files.as_ref().unwrap().reader_width.is_some(),
                "reused floating window must re-fire on_layout_tx"
            );
            if expect_selection {
                rt.update(|_, tx| {
                    let selection = tx.text_selection().expect("selected paragraph");
                    assert_eq!(
                        selection
                            .texts()
                            .iter()
                            .find(|t| t.is_selected())
                            .unwrap()
                            .range(),
                        7..11
                    );
                });
            }
        };
        assert_floating_ready(&mut floating, true);

        // Visibility callback tracks hide/restore without losing the reader.
        floating.update(|s, tx| detached::visibility(s, false, tx));
        assert!(!floating.state.document_window.visible);
        floating.update(|s, tx| detached::visibility(s, true, tx));
        assert!(floating.state.document_window.visible);

        // Close/redock without rendering an empty frame on the floating Runtime (keep_running).
        floating.update(|s, tx| {
            assert_eq!(
                detached::close_request(s, tx),
                rune_theme_codenomad::shell::CloseResponse::Close
            );
            detached::closed(s, tx);
        });
        std::mem::swap(&mut main.state, &mut floating.state);
        main.update(|_, tx| tx.instant());
        for _ in 0..6 {
            main.frame(0.02);
        }
        assert!(crate::files::has_preview(&main.state));

        // Re-detach into the exact same floating Runtime at the same size.
        click(&mut main, "file-detach");
        assert!(main.state.files.as_ref().unwrap().reader_width.is_none());
        std::mem::swap(&mut main.state, &mut floating.state);
        assert_floating_ready(&mut floating, true);

        // Switch away to a new tab and back without rendering an empty frame on floating.
        std::mem::swap(&mut main.state, &mut floating.state);
        main.update(|s, tx| {
            crate::workspace::new_tab(s, tx);
            detached::sync(s, tx);
        });
        assert!(!main.state.document_window.visible);
        main.update(|s, tx| {
            crate::workspace::select_index(s, 0, tx);
            detached::sync(s, tx);
        });
        assert!(main.state.document_window.visible);
        assert!(main.state.files.as_ref().unwrap().reader_width.is_none());
        std::mem::swap(&mut main.state, &mut floating.state);
        assert_floating_ready(&mut floating, false);
        http.quiet().await;
    });
}
