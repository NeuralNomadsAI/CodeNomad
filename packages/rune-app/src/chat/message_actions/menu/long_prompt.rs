use crate::{
    chat::message_actions,
    composer,
    files::test_http::{Http, wait},
    history, platform,
    shell::command_palette,
};
use rune::{Env, Runtime};
use serde_json::json;

#[derive(Clone, Copy, Debug)]
enum Action {
    Palette,
    Slash,
    Edit,
    EditShared,
}

const SESSION: &str = "/workspaces/owned/instance/api/session/session";

async fn fixture(
    http: &Http,
    shared: bool,
) -> (
    Runtime<crate::State>,
    codenomad_client::Receiver<()>,
    serde_json::Value,
) {
    let mib = if shared { 5 } else { 8 };
    let original = "x".repeat(mib * 1024 * 1024) + "FIN";
    let prompt = json!({"id":"prompt","type":"user","time":{"created":1},"text":original});
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    s.composer.picker.bind(http.backend.clone());
    s.transcript_display.messages.backend = Some(http.backend.clone());
    s.messages = if shared {
        // Only a directed continuation must retain both the anchor and its neighbor.
        let backend = http.backend.clone();
        let read = tokio::spawn(async move {
            backend
                .page(json!({"kind":"before","messageID":"anchor"}))
                .await
        });
        let request = http.accept().await;
        let window = json!({
            "status":"window","latest":false,"older":null,"resume":request.body["target"],
            "newer":{"kind":"after","messageID":"anchor"},
            "messages":[prompt, {
                "id":"anchor","type":"user","time":{"created":2},"text":"y".repeat(5 * 1024 * 1024)
            }]
        });
        request.reply(200, window).await;
        let page = wait(read).await.unwrap().unwrap();
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.rows[0].id, "prompt");
        s.history_detached = page.newer.is_some();
        page.rows
    } else {
        history::decode(json!({
            "status":"window","messages":[prompt],"latest":true,"older":null,"newer":null
        }))
        .unwrap()
        .rows
    };
    let (wake, ready) = codenomad_client::bounded(1);
    s.wake = std::sync::Arc::new(move || {
        let _ = wake.try_send(());
    });
    let rt = Runtime::new(s, |_, _| rune::el(), (800., 600.), Env::new(false, 1.));
    (rt, ready, prompt)
}

/// `too_large`: the window holds only the stand-in of a prompt too large to be sent.
async fn exercise(action: Action, fail: bool, too_large: bool) {
    let http = Http::new().await;
    let (mut rt, ready, prompt) = fixture(&http, matches!(action, Action::EditShared)).await;
    let original = prompt["text"].as_str().unwrap();
    if too_large {
        rt.update(|s, _| {
            s.messages = history::decode(json!({
                "status":"window","latest":true,"older":null,"newer":null,
                "messages":[{"id":"prompt","type":"user","time":{"created":1},"tooLarge":true,"text":""}]
            }))
            .unwrap()
            .rows;
        });
    }
    let resident = rt.state.messages[0].body.len();
    rt.update(|s, tx| {
        if fail {
            s.draft.replace_text("draft");
        }
        match action {
            Action::Palette => command_palette::run_undo(s, tx),
            Action::Slash => {
                s.draft.replace_text("/undo");
                composer::send(s, tx, false);
                assert!(s.composer.builtin_slash.pending());
                if fail {
                    s.draft.replace_text("draft");
                }
            }
            Action::Edit | Action::EditShared => {
                let edit = super::entries_with_id(s, &s.messages[0], "prompt")
                    .into_iter()
                    .find(|entry| entry.menu_key == "revert")
                    .unwrap();
                assert!(!edit.disabled);
                (edit.press)(s, tx);
            }
        }
    });
    let mut request = http.accept().await;
    if request.header.starts_with(&format!("GET {SESSION} ")) {
        request
            .reply(200, json!({"data":{"id":"session","revert":null}}))
            .await;
        request = http.accept().await;
    }
    let read = request
        .header
        .starts_with(&format!("GET {SESSION}/message/prompt "));
    assert!(read, "{action:?} staged before reading the prompt");
    if !fail {
        request.reply(200, json!({"data":prompt})).await;
        request = http.accept().await;
        assert!(
            request
                .header
                .starts_with(&format!("POST {SESSION}/revert/stage "))
        );
        assert_eq!(request.body, json!({"messageID":"prompt"}));
    }
    if fail {
        request.reply(503, json!({})).await;
    } else {
        request
            .reply(200, json!({"data":{"messageID":"prompt"}}))
            .await;
    }
    wait(ready.recv()).await.unwrap();
    rt.update(|s, tx| {
        assert!(match action {
            Action::Palette => command_palette::poll(s, tx),
            Action::Slash => composer::slash_builtin::poll(s, tx),
            Action::Edit | Action::EditShared => message_actions::poll(s, tx),
        });
    });
    // Refused: nothing is reverted, whatever is read again afterwards.
    let after = std::time::Duration::from_millis(80);
    if fail && let Ok(request) = tokio::time::timeout(after, http.accept()).await {
        assert!(
            !request.header.starts_with("POST "),
            "{action:?}: {}",
            request.header
        );
    }
    let draft = &rt.state.draft.text;
    let expected = if fail { "draft" } else { original };
    assert!(
        draft == expected,
        "{action:?}: resident={resident}, read={read}, draft={}, FIN={}",
        draft.len(),
        draft.ends_with("FIN")
    );
}

#[test]
fn palette_restores_full_prompt() {
    platform::block_on(exercise(Action::Palette, false, false));
}

#[test]
fn slash_undo_restores_full_prompt() {
    platform::block_on(exercise(Action::Slash, false, false));
}

#[test]
fn edit_menu_restores_full_prompt() {
    platform::block_on(exercise(Action::Edit, false, false));
}

#[test]
fn edit_menu_restores_prompt_from_shared_window() {
    platform::block_on(exercise(Action::EditShared, false, false));
}

#[test]
fn failures_preserve_the_draft() {
    for action in [Action::Palette, Action::Slash, Action::Edit] {
        platform::block_on(exercise(action, true, false));
    }
}

#[test]
fn undo_and_edit_of_a_too_large_prompt_read_its_stored_text() {
    for action in [Action::Palette, Action::Edit] {
        platform::block_on(exercise(action, false, true));
    }
}

#[test]
fn an_unreadable_too_large_prompt_is_not_reverted() {
    for action in [Action::Palette, Action::Edit] {
        platform::block_on(exercise(action, true, true));
    }
}

#[test]
fn changing_scope_during_prompt_read_stops_undo_before_stage() {
    platform::block_on(async {
        let http = Http::new().await;
        let (mut rt, ready, _) = fixture(&http, false).await;
        rt.update(command_palette::run_undo);
        http.accept()
            .await
            .reply(200, json!({"data":{"id":"session","revert":null}}))
            .await;
        let read = http.accept().await;
        assert!(
            read.header
                .starts_with(&format!("GET {SESSION}/message/prompt "))
        );
        rt.update(|s, _| {
            s.renew_scope();
            s.draft.replace_text("another session");
        });
        read.disconnected().await;
        wait(ready.recv()).await.unwrap();
        rt.update_if(command_palette::poll);
        http.quiet().await;
        assert_eq!(rt.state.draft.text, "another session");
    });
}

#[test]
fn prompt_read_preserves_unauthorized_status() {
    platform::block_on(async {
        let http = Http::new().await;
        let (rt, _, _) = fixture(&http, false).await;
        let row = rt.state.messages[0].clone();
        let backend = http.backend.clone();
        let read = tokio::spawn(async move { backend.user_message_text(&row).await });
        http.accept().await.reply(401, json!({})).await;
        let error = wait(read).await.unwrap().unwrap_err();
        assert!(codenomad_client::session_actions::is_unauthorized(
            error.as_ref()
        ));
    });
}

#[test]
fn copy_full_prompt_preserves_clipboard_on_refusal_or_newer_copy() {
    platform::block_on(async {
        let http = Http::new().await;
        let clipboard = rune::clipboard::memory();
        for (status, newer, switched) in [
            (200, false, false),
            (503, false, false),
            (200, true, false),
            (200, false, true),
        ] {
            let (mut rt, ready, prompt) = fixture(&http, false).await;
            let original = prompt["text"].as_str().unwrap();
            rt.use_clipboard(&clipboard);
            clipboard.set_text("previous");
            rt.update(|s, tx| {
                let copy = super::entries_with_id(s, &s.messages[0], "prompt")
                    .into_iter()
                    .find(|entry| entry.menu_key == "copy")
                    .unwrap();
                assert!(!copy.disabled);
                (copy.press)(s, tx);
            });
            rt.frame(0.0);
            let immediate = clipboard.text().unwrap();
            if immediate.as_str() != "previous" {
                assert!(
                    immediate.as_str() == original,
                    "resident={}, copied={}, FIN={}",
                    rt.state.messages[0].body.len(),
                    immediate.len(),
                    immediate.ends_with("FIN")
                );
                return;
            }
            let request = http.accept().await;
            assert!(
                request
                    .header
                    .starts_with(&format!("GET {SESSION}/message/prompt "))
            );
            let expected = if newer {
                clipboard.set_text("newer");
                "newer"
            } else if switched {
                rt.update(|s, _| s.renew_scope());
                "previous"
            } else if status == 503 {
                "previous"
            } else {
                original
            };
            if status == 200 {
                request.reply(status, json!({"data":prompt})).await;
            } else {
                request.reply(status, json!({})).await;
            }
            wait(ready.recv()).await.unwrap();
            rt.update_if(message_actions::poll);
            rt.update_if(crate::chat::tools::children::Children::poll_actions);
            rt.frame(0.0);
            assert!(
                clipboard.text().unwrap().as_str() == expected,
                "HTTP {status}, newer={newer}"
            );
        }
    });
}
