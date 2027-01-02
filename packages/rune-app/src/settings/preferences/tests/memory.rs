use super::*;
use crate::settings::memory::action;

const SESSION_GET: &str = "GET /workspaces/project/instance/api/session/session HTTP/1.1";

async fn reply_location(req: Request) {
    assert_eq!(req.first, SESSION_GET);
    req.reply(
        200,
        json!({"data":{"id":"session","location":{"directory":"/repo"}}}),
    )
    .await;
}

async fn loaded_project_memory() -> (TcpListener, Preferences, Value) {
    let (listener, mut prefs) = fixture().await;
    prefs.provider_target = Some(crate::settings::providers::Target::fixture(
        prefs.backend.clone().unwrap(),
        "project",
        Some("session"),
    ));
    prefs.memory.show(true);
    poll_next_request(&mut prefs, &listener)
        .await
        .reply(200, json!({"enabled":true}))
        .await;
    reply_location(poll_next_request(&mut prefs, &listener).await).await;
    let list = json!({
        "scopeKey":"a".repeat(64), "cleanupDirectory":"/repo", "cleanupWritable":true,
        "observedAt":"2026-01-02T00:00:00Z",
        "entries":[{
            "id":"entry", "title":"Title", "type":"fact", "text":"Before",
            "createdAt":"2026-01-01T00:00:00Z", "updatedAt":"2026-01-01T00:00:00Z",
            "revision":"b".repeat(64), "flagged":false
        }]
    });
    let req = request(&listener).await;
    assert_eq!(req.body["context"]["directory"], "/repo");
    req.reply(200, list.clone()).await;
    wait_until(|| {
        prefs.poll();
        prefs.memory.review_first_edit().is_some()
    })
    .await;
    (listener, prefs, list)
}

#[test]
fn audit_prefs_global_memory_remains_readable_when_project_is_offline() {
    use crate::settings::memory::{review::Action, review_action};
    use codenomad_client::settings::memory::Scope;
    platform::block_on(async {
        for online in [true, false] {
            let (listener, mut prefs, mut list) = loaded_project_memory().await;
            prefs
                .provider_target
                .as_mut()
                .unwrap()
                .native_transport(online);
            prefs.poll();
            assert!(review_action(&mut prefs, Action::Scope(Scope::Global)));
            if online {
                let get = poll_next_request(&mut prefs, &listener).await;
                assert_eq!(get.first, SESSION_GET);
                get.reply(503, json!({})).await;
            }
            let req = poll_next_request(&mut prefs, &listener).await;
            assert_eq!(req.first, "POST /api/memory HTTP/1.1");
            assert_eq!(
                req.body,
                json!({"operation":{"scope":"global","action":"list"}})
            );
            list["scopeKey"] = json!("global");
            req.reply(200, list).await;
            wait_until(|| {
                prefs.poll();
                prefs.memory.review_first_edit().is_some()
            })
            .await;
            review_action(&mut prefs, Action::Tidy);
            assert!(!prefs.memory.cancel_cleanup_confirmation());
        }
    });
}

#[test]
fn audit_prefs_memory_move_blocks_forget_until_location_is_revalidated() {
    use crate::settings::memory::{review::Action, review_action};
    use codenomad_client::transport::{Event, WorkspaceEvent};
    platform::block_on(async {
        let (listener, prefs, _) = loaded_project_memory().await;
        let edit = prefs.memory.review_first_edit().unwrap();
        assert!(prefs.memory.review_writable(&edit));
        let root = crate::init();
        *root.settings.shared.borrow_mut() = prefs;
        crate::settings::connection_event(
            &root,
            &Event::Workspace(WorkspaceEvent::SessionMoved {
                workspace_id: "project".into(),
                session_id: "session".into(),
            }),
            true,
        );
        let mut prefs = root.settings.shared.take();
        prefs.poll();
        assert!(!review_action(
            &mut prefs,
            Action::Write(edit.clone(), None)
        ));
        let get = request(&listener).await;
        assert_eq!(get.first, SESSION_GET);
        get.reply(503, json!({})).await;
        wait_until(|| prefs.poll()).await;
        assert!(!review_action(&mut prefs, Action::Write(edit, None)));
    });
}

#[test]
fn audit_prefs_memory_move_during_forget_attestation_blocks_delete_before_next_poll() {
    use crate::settings::memory::{review::Action, review_action};
    platform::block_on(async {
        let (listener, mut prefs, _) = loaded_project_memory().await;
        let backend = prefs.backend.clone().unwrap();
        let (watch, task) = PreferencesWatch::task(backend.clone(), None, Arc::new(|| {}));
        platform::spawn(task);
        let mut events = request(&listener).await;
        assert!(events.first.starts_with("GET /api/events?"));
        events
            .socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        wait_until(|| watch.is_connected()).await;
        attest(&listener, &backend, "profile-a").await;

        let edit = prefs.memory.review_first_edit().unwrap();
        assert!(review_action(&mut prefs, Action::Write(edit.clone(), None)));
        let (wake, settled) = bounded(1);
        prefs.window_wake = Some(Arc::new(move || {
            let _ = wake.try_send(());
        }));
        assert!(prefs.poll());
        let meta = request(&listener).await;
        assert_eq!(meta.first, "GET /api/meta HTTP/1.1");
        assert!(settled.try_recv().is_err());

        // Only the stream hub sees the move before the worker resumes.
        let revision = || backend.client.location_revision("project", Some("session"));
        let before = revision();
        events
            .socket
            .write_all(
                b"data: {\"type\":\"instance.event\",\"instanceId\":\"project\",\"event\":{\"type\":\"session.moved\",\"data\":{\"sessionID\":\"session\"}}}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| revision() != before).await;
        meta.reply(200, json!({"apiContract":1,"serverId":"profile-a"}))
            .await;
        timeout(Duration::from_secs(30), async {
            while settled.try_recv().is_err() {
                if let Ok(Ok((socket, _))) =
                    timeout(Duration::from_millis(20), listener.accept()).await
                {
                    let req = read_request(socket, Duration::from_secs(30)).await;
                    assert_ne!(req.body["operation"]["action"], "delete", "{}", req.first);
                }
            }
        })
        .await
        .unwrap();
        prefs.poll();
        assert!(matches!(
            prefs.memory.review_write_result(&edit),
            Some(Err(_))
        ));
        assert!(!prefs.memory.has_unconfirmed_entry_write());
    });
}

#[test]
fn audit_prefs_memory_confirmed_readback_clears_unsaved_draft() {
    use crate::settings::memory::{
        editor::Editor,
        review::{Action, Fields},
        review_action,
    };
    platform::block_on(async {
        let (listener, mut prefs, mut list) = loaded_project_memory().await;
        let edit = prefs.memory.review_first_edit().unwrap();
        let mut editor = Editor::default();
        editor.open(edit.clone());
        editor.edit_text("After");
        let fields = Fields {
            title: edit.entry.title.clone(),
            kind: edit.entry.kind,
            text: editor.draft_text().into(),
        };
        assert!(review_action(&mut prefs, Action::Write(edit, Some(fields))));
        editor.mark_submitted();
        let save = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(save.body["operation"]["content"]["text"], "After");
        drop(save);
        let location = poll_next_request(&mut prefs, &listener).await;
        prefs
            .memory
            .poll_editor(prefs.backend.as_ref(), &mut editor);
        reply_location(location).await;
        list["entries"][0]["text"] = json!("After");
        list["entries"][0]["revision"] = json!("c".repeat(64));
        request(&listener).await.reply(200, list).await;
        wait_until(|| {
            prefs.poll();
            prefs
                .memory
                .poll_editor(prefs.backend.as_ref(), &mut editor);
            prefs
                .memory
                .review_first_edit()
                .is_some_and(|e| e.entry.text == "After")
        })
        .await;
        assert!(!prefs.memory.has_unconfirmed_entry_write());
        assert!(
            !editor.has_unsaved(),
            "the saved text must not prompt for discard"
        );
    });
}

#[test]
fn audit_prefs_memory_other_namespace_cannot_confirm_lost_delete() {
    use crate::settings::memory::{review::Action, review_action};
    platform::block_on(async {
        let (listener, mut prefs, mut list) = loaded_project_memory().await;
        let edit = prefs.memory.review_first_edit().unwrap();
        assert!(review_action(&mut prefs, Action::Write(edit, None)));
        let delete = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(delete.body["operation"]["action"], "delete");
        drop(delete);
        let location = poll_next_request(&mut prefs, &listener).await;
        assert!(prefs.memory.has_unconfirmed_entry_write());
        reply_location(location).await;
        // The repository at the same path now has a different Git remote.
        list["scopeKey"] = json!("d".repeat(64));
        list["entries"] = json!([]);
        request(&listener).await.reply(200, list).await;
        wait_until(|| {
            prefs.poll();
            prefs.memory.review_first_edit().is_none()
        })
        .await;
        assert!(prefs.memory.has_unconfirmed_entry_write());
    });
}

#[cfg(not(mobile))]
async fn confirmed_tidy() -> (
    TcpListener,
    crate::State,
    rune::Runtime<crate::settings::view::Window>,
    Value,
) {
    use crate::settings::memory::{cleanup, review::Action, review_action};
    let (listener, mut prefs, list) = loaded_project_memory().await;
    let mut backend = prefs.backend.clone().unwrap();
    let project = crate::catalog::Project {
        id: "project".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let mut root = crate::init();
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(backend.clone());
    launcher.project = Some(project.clone());
    root.screen = crate::Screen::Launcher(Box::new(launcher));
    root.workspace = Some(crate::workspace::Ui::new());
    root.workspace.as_mut().unwrap().fixture_ready();
    crate::workspace::opened(&mut root, &project);
    backend.workspace = project.id;
    backend.session = "session".into();
    crate::workspace::bound(&mut root, &backend);
    root.show_chat();
    assert!(review_action(&mut prefs, Action::Tidy));
    let (shared, mut window) = super::missions::make_window(prefs);
    root.settings.shared = shared;
    window.frame(0.02);
    super::missions::click(&mut window, "file-decision-confirm");
    assert!(cleanup::poll(&mut root, &mut rune::Tx::default()));
    request(&listener)
        .await
        .reply(200, json!({"enabled":true}))
        .await;
    (listener, root, window, list)
}

#[cfg(not(mobile))]
#[test]
fn audit_prefs_tidy_stops_if_project_namespace_changes_at_the_same_path() {
    use crate::settings::memory::cleanup;
    platform::block_on(async {
        let (listener, mut root, _window, mut list) = confirmed_tidy().await;
        list["scopeKey"] = json!("d".repeat(64));
        let check = request(&listener).await;
        assert_eq!(check.first, "POST /api/memory HTTP/1.1");
        assert_eq!(
            check.body["operation"],
            json!({"scope":"project","action":"list"})
        );
        assert_eq!(check.body["context"]["directory"], "/repo");
        check.reply(200, list).await;
        wait_until(|| cleanup::poll(&mut root, &mut rune::Tx::default())).await;
        while let Ok(req) = timeout(Duration::from_millis(150), request(&listener)).await {
            assert_ne!(
                req.first, "POST /workspaces/project/instance/api/session HTTP/1.1",
                "consent for the old project must not create a session in the new one"
            );
        }
        assert!(root.settings.memory_cleanup.is_none());
    });
}

#[test]
fn memory_settings_are_demanded_and_failed_writes_only_read_back() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        assert!(!prefs.poll());
        prefs.memory.show(true);
        assert!(prefs.poll());
        let initial = request(&listener).await;
        assert_eq!(initial.first, "GET /api/memory/settings HTTP/1.1");
        prefs.memory.invalidate();
        prefs.memory.invalidate();
        initial.reply(200, json!({"enabled":false})).await;
        wait_until(|| prefs.poll()).await;
        let trailing = request(&listener).await;
        assert_eq!(trailing.first, "GET /api/memory/settings HTTP/1.1");
        trailing.reply(200, json!({"enabled":false})).await;
        wait_until(|| prefs.poll()).await;
        action(&mut prefs, Some(true));
        assert!(prefs.poll());
        let put = request(&listener).await;
        assert_eq!(put.first, "PUT /api/memory/settings HTTP/1.1");
        assert_eq!(put.body, json!({"enabled":true}));
        prefs.memory.show(false);
        put.reply(503, json!({})).await;
        let readback = request(&listener).await;
        assert_eq!(readback.first, "GET /api/memory/settings HTTP/1.1");
        readback.reply(200, json!({"enabled":true})).await;
        wait_until(|| {
            prefs.poll();
            !prefs.memory.has_pending_write()
        })
        .await;
        assert!(!prefs.memory.has_unconfirmed_write());
        prefs.memory.invalidate();
        assert!(!prefs.poll());
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    });
}

#[test]
fn failed_memory_reads_keep_the_last_confirmed_switch_value() {
    fn view(prefs: &Preferences, _: &mut rune::Cx<Preferences>) -> rune::El {
        let help = crate::settings::ExternalLink::default();
        crate::strings::with_locale("en", || {
            let mut layers = Vec::new();
            crate::settings::memory::view::<Preferences>(
                prefs,
                &help,
                &mut layers,
                |_, _| {},
                |_| None,
                |_, _| {},
                |_, _| {},
            )
        })
    }

    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.memory.show(true);
        assert!(prefs.poll());
        request(&listener)
            .await
            .reply(200, json!({"enabled":true}))
            .await;
        wait_until(|| prefs.poll()).await;
        prefs.memory.invalidate();
        assert!(prefs.poll());
        request(&listener).await.reply(503, json!({})).await;
        wait_until(|| prefs.poll()).await;
        let mut rt = rune::Runtime::new(prefs, view, (600.0, 340.0), rune::Env::new(false, 1.0));
        rt.frame(0.02);
        let tree = rt.accessibility_json();
        let switch = find_role_name(&tree, "switch", "Memory").expect("memory setting");
        assert_eq!(switch["role"], "switch");
        assert!(
            switch["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|state| state == "checked"))
        );
        assert!(find_role_name(&tree, "alert", "Memory is unavailable.").is_some());
        assert!(find_role_name(&tree, "button", "Try again").is_some());
    });
}

#[test]
fn reauthentication_on_same_server_keeps_open_memory_edit_saveable_and_different_profile_invalidates()
 {
    use crate::settings::memory::{
        editor::Editor,
        review::{Action, Fields},
        review_action,
    };

    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let rev = "a".repeat(64);
        let next_rev = "b".repeat(64);
        let before = prefs.backend.as_ref().unwrap().clone();
        attest(&listener, &before, "profile-a").await;
        prefs.memory.show(true);
        assert!(prefs.poll());
        let pre_settings_meta = request(&listener).await;
        assert_eq!(pre_settings_meta.first, "GET /api/meta HTTP/1.1");
        pre_settings_meta
            .reply(
                200,
                json!({
                    "apiContract": 1,
                    "serverId": "profile-a",
                    "capabilities": ["settings-atomic-patches"]
                }),
            )
            .await;
        let settings_req = request(&listener).await;
        assert_eq!(settings_req.first, "GET /api/memory/settings HTTP/1.1");
        settings_req.reply(200, json!({"enabled": true})).await;
        let post_settings_meta = request(&listener).await;
        assert_eq!(post_settings_meta.first, "GET /api/meta HTTP/1.1");
        post_settings_meta
            .reply(
                200,
                json!({
                    "apiContract": 1,
                    "serverId": "profile-a",
                    "capabilities": ["settings-atomic-patches"]
                }),
            )
            .await;
        wait_until(|| prefs.poll()).await;

        let pre_list_meta = request(&listener).await;
        assert_eq!(pre_list_meta.first, "GET /api/meta HTTP/1.1");
        pre_list_meta
            .reply(
                200,
                json!({
                    "apiContract": 1,
                    "serverId": "profile-a",
                    "capabilities": ["settings-atomic-patches"]
                }),
            )
            .await;
        let list_req = request(&listener).await;
        assert_eq!(list_req.first, "POST /api/memory HTTP/1.1");
        assert_eq!(list_req.body["operation"]["action"], "list");
        let list_body = json!({
            "scope": "global",
            "scopeKey": "global",
            "observedAt": "2026-01-01T00:00:00Z",
            "entries": [{
                "id": "entry-1",
                "title": "Original",
                "type": "fact",
                "text": "Original text",
                "createdAt": "2026-01-01T00:00:00Z",
                "updatedAt": "2026-01-01T00:00:00Z",
                "revision": rev,
                "flagged": false
            }]
        });
        list_req.reply(200, list_body.clone()).await;
        let post_list_meta = request(&listener).await;
        assert_eq!(post_list_meta.first, "GET /api/meta HTTP/1.1");
        post_list_meta
            .reply(
                200,
                json!({
                    "apiContract": 1,
                    "serverId": "profile-a",
                    "capabilities": ["settings-atomic-patches"]
                }),
            )
            .await;
        wait_until(|| prefs.poll()).await;

        let edit = prefs
            .memory
            .review_first_edit()
            .expect("loaded memory edit");
        assert!(prefs.memory.review_is_current(&edit));
        assert!(prefs.memory.review_writable(&edit));
        let mut editor = Editor::default();
        editor.open(edit.clone());
        editor.edit_text("Edited before reauth");
        assert!(
            !prefs
                .memory
                .poll_editor(prefs.backend.as_ref(), &mut editor)
        );
        assert!(editor.shown());
        assert_eq!(editor.draft_text(), "Edited before reauth");

        // Re-authenticate on the same server (new client_id, same base + server_identity).
        let reauthed = Backend::connect(&before.base, "").await.unwrap();
        attest(&listener, &reauthed, "profile-a").await;
        assert_ne!(reauthed.client_id, before.client_id);
        prefs.bind(Some(reauthed));
        assert!(prefs.poll());
        assert!(
            !prefs
                .memory
                .poll_editor(prefs.backend.as_ref(), &mut editor)
        );
        assert!(editor.shown());
        assert_eq!(editor.draft_text(), "Edited before reauth");
        // The open edit must remain current while the fresh list is in flight (no false conflict).
        assert!(prefs.memory.review_is_current(&edit));
        assert!(!prefs.memory.review_writable(&edit));

        let mut saw_list = false;
        let mut saw_settings = false;
        let mut saw_config = false;
        let mut saw_state = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !saw_list
            || !saw_settings
            || !saw_config
            || !saw_state
            || prefs.memory.busy()
            || !prefs.memory.review_writable(&edit)
        {
            prefs.poll();
            if saw_list
                && saw_settings
                && saw_config
                && saw_state
                && !prefs.memory.busy()
                && prefs.memory.review_writable(&edit)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "re-authentication did not settle in time: saw_list={saw_list}, saw_settings={saw_settings}, saw_config={saw_config}, saw_state={saw_state}, memory_busy={}, review_writable={}, transport_lost={}",
                prefs.memory.busy(),
                prefs.memory.review_writable(&edit),
                prefs.transport_lost()
            );
            if let Ok(Ok((stream, _))) = timeout(Duration::from_millis(20), listener.accept()).await
            {
                let req = read_request(stream, Duration::from_secs(30)).await;
                match req.first.as_str() {
                    "GET /api/meta HTTP/1.1" => {
                        req.reply(
                            200,
                            json!({
                                "apiContract": 1,
                                "serverId": "profile-a",
                                "capabilities": ["settings-atomic-patches"]
                            }),
                        )
                        .await;
                    }
                    "GET /api/storage/config/ui?authoritative=1 HTTP/1.1" => {
                        saw_config = true;
                        req.reply(200, json!({"settings":{"locale":"en"}})).await;
                    }
                    "GET /api/storage/state/ui?authoritative=1 HTTP/1.1" => {
                        saw_state = true;
                        req.reply(200, json!({})).await;
                    }
                    "GET /api/memory/settings HTTP/1.1" => {
                        saw_settings = true;
                        req.reply(200, json!({"enabled": true})).await;
                    }
                    "POST /api/memory HTTP/1.1" if req.body["operation"]["action"] == "list" => {
                        saw_list = true;
                        req.reply(200, list_body.clone()).await;
                    }
                    other => panic!("unexpected request after re-auth: {other}"),
                }
            }
        }
        assert!(prefs.memory.review_writable(&edit));

        let admitted = review_action(
            &mut prefs,
            Action::Write(
                edit.clone(),
                Some(Fields {
                    title: "Updated".into(),
                    text: editor.draft_text().to_owned(),
                    kind: codenomad_client::settings::memory::Kind::Fact,
                }),
            ),
        );
        assert!(admitted);
        editor.mark_submitted();
        let pre_save_meta = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(pre_save_meta.first, "GET /api/meta HTTP/1.1");
        pre_save_meta
            .reply(
                200,
                json!({
                    "apiContract": 1,
                    "serverId": "profile-a",
                    "capabilities": ["settings-atomic-patches"]
                }),
            )
            .await;
        let save_req = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(save_req.first, "POST /api/memory HTTP/1.1");
        assert_eq!(save_req.body["operation"]["action"], "save");
        assert_eq!(save_req.body["operation"]["id"], "entry-1");
        assert_eq!(save_req.body["operation"]["revision"], rev);
        assert_eq!(
            save_req.body["operation"]["content"]["text"],
            "Edited before reauth"
        );
        save_req
            .reply(200, json!({"id": "entry-1", "revision": next_rev}))
            .await;
        let post_write_meta = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(post_write_meta.first, "GET /api/meta HTTP/1.1");
        post_write_meta
            .reply(
                200,
                json!({
                    "apiContract": 1,
                    "serverId": "profile-a",
                    "capabilities": ["settings-atomic-patches"]
                }),
            )
            .await;
        wait_until(|| {
            prefs.poll();
            prefs
                .memory
                .poll_editor(prefs.backend.as_ref(), &mut editor)
        })
        .await;
        assert!(!editor.shown());
        let post_save_meta = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(post_save_meta.first, "GET /api/meta HTTP/1.1");
        post_save_meta
            .reply(
                200,
                json!({
                    "apiContract": 1,
                    "serverId": "profile-a",
                    "capabilities": ["settings-atomic-patches"]
                }),
            )
            .await;
        let post_save_list = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(post_save_list.first, "POST /api/memory HTTP/1.1");
        assert_eq!(post_save_list.body["operation"]["action"], "list");
        let updated_list = json!({
            "scope": "global",
            "scopeKey": "global",
            "observedAt": "2026-01-01T00:01:00Z",
            "entries": [{
                "id": "entry-1",
                "title": "Updated",
                "type": "fact",
                "text": "Edited before reauth",
                "createdAt": "2026-01-01T00:00:00Z",
                "updatedAt": "2026-01-01T00:01:00Z",
                "revision": next_rev,
                "flagged": false
            }]
        });
        post_save_list.reply(200, updated_list).await;
        let post_save_list_meta = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(post_save_list_meta.first, "GET /api/meta HTTP/1.1");
        post_save_list_meta
            .reply(
                200,
                json!({
                    "apiContract": 1,
                    "serverId": "profile-a",
                    "capabilities": ["settings-atomic-patches"]
                }),
            )
            .await;
        wait_until(|| prefs.poll()).await;
        let updated_edit = prefs
            .memory
            .review_first_edit()
            .expect("updated memory edit");
        assert!(prefs.memory.review_is_current(&updated_edit));
        assert!(prefs.memory.review_writable(&updated_edit));

        // Switching to a different server profile while a real HTTP save POST is in flight must
        // invalidate the review, close the stale editor, and ignore the late reply from profile A.
        let wake_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wake_notify = std::sync::Arc::new(tokio::sync::Notify::new());
        let count_signal = wake_count.clone();
        let wake_signal = wake_notify.clone();
        prefs.window_wake = Some(std::sync::Arc::new(move || {
            count_signal.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            wake_signal.notify_waiters();
        }));
        let mut inflight_editor = Editor::default();
        inflight_editor.open(updated_edit.clone());
        inflight_editor.edit_text("In-flight profile A edit");
        assert!(
            !prefs
                .memory
                .poll_editor(prefs.backend.as_ref(), &mut inflight_editor)
        );
        assert!(review_action(
            &mut prefs,
            Action::Write(
                updated_edit.clone(),
                Some(Fields {
                    title: "Stale".into(),
                    text: inflight_editor.draft_text().to_owned(),
                    kind: codenomad_client::settings::memory::Kind::Fact,
                }),
            ),
        ));
        inflight_editor.mark_submitted();
        let held_meta = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(held_meta.first, "GET /api/meta HTTP/1.1");
        held_meta
            .reply(
                200,
                json!({
                    "apiContract": 1,
                    "serverId": "profile-a",
                    "capabilities": ["settings-atomic-patches"]
                }),
            )
            .await;
        let held_save_req = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(held_save_req.first, "POST /api/memory HTTP/1.1");
        assert_eq!(held_save_req.body["operation"]["action"], "save");
        let other = Backend::connect(&before.base, "").await.unwrap();
        attest(&listener, &other, "profile-b").await;
        prefs.bind(Some(other));
        assert!(!prefs.memory.review_is_current(&updated_edit));
        assert!(!prefs.memory.review_writable(&updated_edit));
        assert!(
            prefs
                .memory
                .poll_editor(prefs.backend.as_ref(), &mut inflight_editor)
        );
        assert!(!inflight_editor.shown());
        let before_reply = wake_count.load(std::sync::atomic::Ordering::SeqCst);
        held_save_req
            .reply(200, json!({"id": "entry-1", "revision": "c".repeat(64)}))
            .await;
        // Wait specifically for the post-write /api/meta and wake emitted after replying to
        // profile A's held POST while also serving any concurrent profile-B refresh reads.
        let mut saw_post_meta = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !saw_post_meta || wake_count.load(std::sync::atomic::Ordering::SeqCst) <= before_reply
        {
            assert!(
                std::time::Instant::now() < deadline,
                "late profile-A write task did not finish and notify wake: saw_post_meta={saw_post_meta}"
            );
            if let Ok(Ok((stream, _))) = timeout(Duration::from_millis(20), listener.accept()).await
            {
                let req = read_request(stream, Duration::from_secs(30)).await;
                match req.first.as_str() {
                    "GET /api/meta HTTP/1.1" => {
                        saw_post_meta = true;
                        req.reply(
                            200,
                            json!({
                                "apiContract": 1,
                                "serverId": "profile-b",
                                "capabilities": ["settings-atomic-patches"]
                            }),
                        )
                        .await;
                    }
                    "GET /api/storage/config/ui?authoritative=1 HTTP/1.1" => {
                        req.reply(200, json!({"settings":{"locale":"en"}})).await;
                    }
                    "GET /api/storage/state/ui?authoritative=1 HTTP/1.1" => {
                        req.reply(200, json!({})).await;
                    }
                    "GET /api/memory/settings HTTP/1.1" => {
                        req.reply(200, json!({"enabled": false})).await;
                    }
                    other => {
                        panic!("unexpected request while draining late profile-A write: {other}")
                    }
                }
            }
        }
        prefs.poll();
        assert!(
            !prefs
                .memory
                .poll_editor(prefs.backend.as_ref(), &mut inflight_editor)
        );
        assert!(!prefs.memory.review_is_current(&updated_edit));
        assert!(!inflight_editor.shown());
    });
}

#[test]
fn failed_pre_write_refresh_surfaces_read_error_instead_of_false_conflict() {
    use crate::settings::memory::{
        editor::Editor,
        review::{Action, Fields},
        review_action,
    };

    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let rev = "a".repeat(64);
        prefs.memory.show(true);
        assert!(prefs.poll());
        request(&listener)
            .await
            .reply(200, json!({"enabled": true}))
            .await;
        wait_until(|| prefs.poll()).await;

        let list_req = request(&listener).await;
        assert_eq!(list_req.body["operation"]["action"], "list");
        list_req
            .reply(
                200,
                json!({
                    "scopeKey": "global",
                    "observedAt": "2026-01-01T00:00:00Z",
                    "entries": [{
                        "id": "entry-1",
                        "title": "Original",
                        "type": "fact",
                        "text": "Original text",
                        "createdAt": "2026-01-01T00:00:00Z",
                        "updatedAt": "2026-01-01T00:00:00Z",
                        "revision": rev,
                        "flagged": false
                    }]
                }),
            )
            .await;
        wait_until(|| prefs.poll()).await;

        let edit = prefs.memory.review_first_edit().expect("loaded edit");
        let mut editor = Editor::default();
        editor.open(edit.clone());
        editor.edit_text("Updated text");
        assert!(review_action(
            &mut prefs,
            Action::Write(
                edit.clone(),
                Some(Fields {
                    title: "Original".into(),
                    text: "Updated text".into(),
                    kind: codenomad_client::settings::memory::Kind::Fact,
                }),
            ),
        ));
        editor.mark_submitted();

        // An invalidation arriving before the pending write starts forces a refresh first.
        prefs.memory.invalidate();
        assert!(prefs.poll());
        let mut saw_list = false;
        while !saw_list {
            let req = request(&listener).await;
            if req.first == "GET /api/memory/settings HTTP/1.1" {
                req.reply(200, json!({"enabled": true})).await;
            } else {
                assert_eq!(req.body["operation"]["action"], "list");
                saw_list = true;
                req.reply(503, json!({"code": "unreadable"})).await;
            }
        }
        wait_until(|| {
            prefs.poll();
            prefs
                .memory
                .poll_editor(prefs.backend.as_ref(), &mut editor)
        })
        .await;
        assert!(!editor.busy());
        assert_eq!(
            prefs.memory.review_write_result(&edit),
            Some(Err("settings.memory.error.unreadable"))
        );
    });
}

fn find_role_name<'a>(
    tree: &'a rune::rune_json::Value,
    role: &str,
    name: &str,
) -> Option<&'a rune::rune_json::Value> {
    if tree["role"] == role && tree["name"] == name {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_role_name(child, role, name))
}
