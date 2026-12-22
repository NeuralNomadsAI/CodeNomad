use super::super::*;
use super::{MockCleanupServer, cleanup_runtime, drive_cleanup, send_key, settle};
use crate::{catalog::Session, shell::command_palette};
use serde_json::json;

#[test]
fn command_palette_and_shortcut_open_confirm_and_cancel_safely() {
    let server = MockCleanupServer::start(|_| (200, json!({})));
    let mut rt = cleanup_runtime(
        server.backend.clone(),
        vec![
            Session {
                id: "ses_active".into(),
                title: "Active".into(),
            },
            Session {
                id: "ses_blank".into(),
                title: "Blank".into(),
            },
        ],
        Some("ses_active"),
    );

    // Command palette exposes cleanup-blank-sessions when a project is open.
    assert_eq!(
        command_palette::item_disabled(&rt.state, "cleanup-blank-sessions"),
        Some(false)
    );

    // Custom shortcut opens confirmation dialog with Cancel focused.
    let trigger = rune_theme_codenomad::shell::command_palette::TRIGGER;
    rt.update(move |_, tx| tx.focus(trigger, true));
    settle(&mut rt);
    send_key(&mut rt, Key::Function(8), Mods::default());
    assert!(is_open(&rt.state));
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(theme::DIALOG) && el.role == "alertdialog")
    );
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(theme::CANCEL) && el.focused)
    );

    // Outside backdrop click does not dismiss (matches Solid dismissible: false).
    rt.pointer_down(8.0, 8.0);
    rt.pointer_up(8.0, 8.0);
    settle(&mut rt);
    assert!(is_open(&rt.state));

    // Escape is consumed without dismissing (matches Solid dismissible: false).
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(is_open(&rt.state));

    // Pressing Enter on default Cancel focus cancels instead of confirming destructively.
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert!(!rt.state.blank_cleanup.is_sweeping());
    assert!(server.requests().is_empty());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(trigger) && el.focused)
    );

    // Executing from Command Palette also opens confirmation; Enter on Cancel restores focus.
    rt.update(|s, tx| command_palette::open(s, tx));
    settle(&mut rt);
    assert!(command_palette::is_open(&rt.state));
    rt.state.command_palette.query_for_test("scrub");
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!command_palette::is_open(&rt.state));
    assert!(is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(is_open(&rt.state));
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert!(server.requests().is_empty());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(trigger) && el.focused)
    );
}

#[test]
fn confirmed_cleanup_deletes_verified_blank_sessions_protects_work_and_emits_toast() {
    let server = MockCleanupServer::start(|first| {
        if first.starts_with("POST /api/workspaces/ws-clean/session-cleanup/") {
            return (200, json!({"deleted": true}));
        }
        if first.contains("/api/session/ses_non_empty/message?") {
            return (200, json!({"data": [{"id": "msg-1"}], "cursor": {}}));
        }
        if first.contains("/message?") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.starts_with("GET /workspaces/ws-clean/instance/api/session/ses_blank_1 HTTP/") {
            return (
                200,
                json!({"data": {"id": "ses_blank_1", "projectID": "proj-1", "location": {"directory": "/repo"}, "time": {"updated": 1}}}),
            );
        }
        if first.starts_with("GET /workspaces/ws-clean/instance/api/session/ses_blank_2 HTTP/") {
            return (
                200,
                json!({"data": {"id": "ses_blank_2", "projectID": "proj-1", "location": {"directory": "/repo"}, "time": {"updated": 2}}}),
            );
        }
        if first.contains("/inbox") {
            return (200, json!({"data": []}));
        }
        if first.contains("parentID=") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.contains("/api/session/active") {
            return (200, json!({"data": {}}));
        }
        (404, json!({}))
    });

    let mut rt = cleanup_runtime(
        server.backend.clone(),
        vec![
            Session {
                id: "ses_active".into(),
                title: "Active".into(),
            },
            Session {
                id: "ses_draft".into(),
                title: "Draft".into(),
            },
            Session {
                id: "ses_cn_schedule_1".into(),
                title: "Schedule".into(),
            },
            Session {
                id: "ses_non_empty".into(),
                title: "Used".into(),
            },
            Session {
                id: "ses_blank_1".into(),
                title: "Blank 1".into(),
            },
            Session {
                id: "ses_blank_2".into(),
                title: "Blank 2".into(),
            },
        ],
        Some("ses_active"),
    );

    // Save a local draft on ses_draft so it is locally protected.
    let draft_backend = Backend {
        workspace: "ws-clean".into(),
        session: "ses_draft".into(),
        ..server.backend.clone()
    };
    let active_backend = Backend {
        workspace: "ws-clean".into(),
        session: "ses_active".into(),
        ..server.backend.clone()
    };
    let _ = workspace::bound(&mut rt.state, &draft_backend);
    rt.state.draft = rune::edit::TextEdit::new("unsent text");
    workspace::capture(&mut rt.state);
    let _ = workspace::bound(&mut rt.state, &active_backend);

    let origin = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    for (id, tab) in [
        ("ses_blank_1", "other-server"),
        ("ses_blank_2", origin.as_str()),
    ] {
        rt.state.preview.owners.request(id, "main", tab, None);
        rt.state.preview.sessions.insert(
            id.into(),
            crate::preview::SessionPreview::new("https://example.test/".into(), false),
        );
    }

    // Trigger via shortcut, Tab to Continue, press Enter.
    send_key(&mut rt, Key::Function(8), Mods::default());
    assert!(is_open(&rt.state));
    send_key(&mut rt, Key::Tab, Mods::default());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(theme::CONFIRM) && el.focused)
    );
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));

    drive_cleanup(&mut rt);

    assert_eq!(
        rt.state
            .preview
            .owners
            .get("ses_blank_1")
            .unwrap()
            .instance_id,
        "other-server"
    );
    assert!(rt.state.preview.sessions.contains_key("ses_blank_1"));
    assert!(rt.state.preview.owners.get("ses_blank_2").is_none());
    assert!(!rt.state.preview.sessions.contains_key("ses_blank_2"));

    let remaining: Vec<_> = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .sessions
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(
        remaining,
        vec![
            "ses_active",
            "ses_draft",
            "ses_cn_schedule_1",
            "ses_non_empty"
        ]
    );

    let seen = server.requests();
    assert!(!seen.iter().any(|r| r.contains("ses_active")));
    assert!(!seen.iter().any(|r| r.contains("ses_draft")));
    assert!(!seen.iter().any(|r| r.contains("ses_cn_schedule_1")));
    assert!(
        !seen
            .iter()
            .any(|r| r.starts_with("POST /api/workspaces/ws-clean/session-cleanup/ses_non_empty"))
    );
    assert!(
        seen.iter()
            .any(|r| r.starts_with("POST /api/workspaces/ws-clean/session-cleanup/ses_blank_1"))
    );
    assert!(
        seen.iter()
            .any(|r| r.starts_with("POST /api/workspaces/ws-clean/session-cleanup/ses_blank_2"))
    );

    // Rendered toast bubble matches Solid's pluralized cleanup message.
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Cleaned up 2 blank sessions")),
        "expected cleanup toast in rendered elements"
    );
}

#[test]
fn sessions_added_while_confirm_dialog_is_open_are_not_swept() {
    let server = MockCleanupServer::start(|first| {
        if first.starts_with("POST /api/workspaces/ws-clean/session-cleanup/") {
            return (200, json!({"deleted": true}));
        }
        if first.contains("/message?") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.starts_with("GET /workspaces/ws-clean/instance/api/session/ses_before HTTP/") {
            return (
                200,
                json!({"data": {"id": "ses_before", "projectID": "proj-1", "location": {"directory": "/repo"}, "time": {"updated": 1}}}),
            );
        }
        if first.contains("/inbox") {
            return (200, json!({"data": []}));
        }
        if first.contains("parentID=") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.contains("/api/session/active") {
            return (200, json!({"data": {}}));
        }
        (404, json!({}))
    });

    let mut rt = cleanup_runtime(
        server.backend.clone(),
        vec![Session {
            id: "ses_before".into(),
            title: "Before".into(),
        }],
        None,
    );

    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
    });
    // A blank session arrives while the confirmation dialog is open.
    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .sessions
        .push(Session {
            id: "ses_during_dialog".into(),
            title: "Created During Dialog".into(),
        });

    rt.update(|s, tx| confirm(s, tx));
    drive_cleanup(&mut rt);

    let remaining: Vec<_> = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .sessions
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(remaining, vec!["ses_during_dialog"]);
    assert!(
        !server
            .requests()
            .iter()
            .any(|r| r.contains("ses_during_dialog"))
    );
}
