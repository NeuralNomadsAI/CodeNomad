use super::super::super::catalogue::families::{exact_key, owned_directory_keys};
use super::super::super::{Cache, Entry, Tab, Ui, Workspace, entry};
use super::super::{PendingHydration, hints::apply_hints, poll, share_pending};
use crate::{
    agent::{Handle as AgentHandle, Ui as AgentUi},
    agent_api::{Form, FormOwner, FormsSnapshot, Permission},
    backend::Backend,
    catalog::Project,
    files::test_http::{Http, wait},
};
use codenomad_client::{
    bounded,
    stream::{SessionActivityHint, SessionActivityKind, pending_observation},
};
use serde_json::json;

async fn attested_http(server: &str) -> Http {
    let http = Http::new().await;
    let client = http.backend.clone();
    let task = tokio::spawn(async move { client.attest_server().await });
    http.accept()
        .await
        .reply(200, json!({"apiContract": 1, "serverId": server}))
        .await;
    assert_eq!(wait(task).await.unwrap().unwrap(), server);
    http
}

fn attested_tab(id: &str, path: &str, backend: &Backend) -> Entry {
    let saved = Workspace {
        backend_id: Some("studio".into()),
        server_id: backend.client.server_identity().map(str::to_owned),
        folder: path.into(),
        project_name: None,
        temporary: false,
        occurrence: 0,
        workspace_id: Some(id.into()),
        active_session_id: None,
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let mut tab = entry(id.into(), Tab::Workspace(saved));
    tab.project = Some(Project {
        id: id.into(),
        path: path.into(),
        temporary: false,
    });
    tab.owned_directories = Some((id.into(), owned_directory_keys(path, &[])));
    tab.binding = Some(backend.clone());
    tab.idle_markers.active_hydration_workspace = Some(id.into());
    tab.idle_markers.pending_hydration_workspace = Some(id.into());
    tab.idle_markers.set_known_parent("ses_child", None);
    tab
}

fn activity_hint(
    workspace: &str,
    session: &str,
    directory: &str,
    kind: SessionActivityKind,
) -> SessionActivityHint {
    SessionActivityHint {
        workspace: workspace.into(),
        session: session.into(),
        directory: Some(directory.into()),
        observed: pending_observation(),
        updated: None,
        kind,
    }
}

fn empty_directory_scan(directory: &str) -> FormsSnapshot {
    let mut snapshot = FormsSnapshot::complete(vec![]);
    snapshot.scanned_global_directories = vec![directory.into()];
    snapshot.attempted_global_directories = vec![directory.into()];
    snapshot.external_permissions_known = true;
    snapshot.external_permissions_complete = true;
    snapshot
}

fn queue_pending_hydration(tab: &mut Entry, snapshot: FormsSnapshot) {
    let (out, reply) = bounded(1);
    let (_cancel, _hold) = bounded(1);
    tab.idle_markers.pending_hydration = Some(PendingHydration {
        workspace_id: tab.project.as_ref().unwrap().id.clone(),
        backend: tab.binding.clone(),
        watch_id: 0,
        generation: 0,
        started_at: pending_observation(),
        reply,
        _cancel,
    });
    assert!(out.try_send(snapshot).is_ok());
}

#[derive(Clone, Copy)]
enum LookupReplyMode {
    LocatedElsewhere,
    Deleted,
    LateHintBeforeDelete,
    MissingWorkspace,
    MismatchedSessionDelete,
    PlainForbidden,
}

fn assert_subproject_direct_request_lookup(form: bool, mode: LookupReplyMode) {
    crate::platform::block_on(async {
        let http = attested_http("a").await;
        let other_server = attested_http("b").await.backend;
        let mut s = crate::init();
        let mut ui = Ui::new();
        // `/wt/sub` is closed; parent tab "p" owns `/repo` and worktree `/wt`,
        // while peer "z" sits on another attested server "b".
        ui.entries = vec![
            attested_tab("p", "/repo", &http.backend),
            attested_tab("z", "/repo", &other_server),
        ];
        ui.entries[0].idle_markers.sessions.clear();
        ui.entries[0]
            .owned_directories
            .as_mut()
            .unwrap()
            .1
            .insert(exact_key("/wt").unwrap());

        let sid = "ses_child";
        let ask = |ws: &str| {
            activity_hint(
                ws,
                sid,
                "/wt/sub",
                if form {
                    SessionActivityKind::FormCreated("q".into())
                } else {
                    SessionActivityKind::PermissionAsked("q".into())
                },
            )
        };
        apply_hints(
            &mut ui,
            &mut s,
            0,
            0,
            [ask("p"), ask("z")].into(),
            1.0,
            false,
        );
        poll(&mut s, &mut ui, 2.0, &mut rune::Tx::default());
        assert!(ui.entries[0].idle_markers.has_pending_input_for(sid));

        let request = http.accept().await;
        assert!(
            request
                .header
                .contains("/workspaces/p/instance/api/session/ses_child")
        );
        if matches!(mode, LookupReplyMode::LateHintBeforeDelete) {
            apply_hints(&mut ui, &mut s, 0, 0, [ask("p")].into(), 2.1, false);
        }
        let (status, body) = match mode {
            LookupReplyMode::Deleted | LookupReplyMode::LateHintBeforeDelete => (
                404,
                json!({"_tag": "SessionNotFoundError", "sessionID": sid}),
            ),
            LookupReplyMode::MissingWorkspace => (404, json!({"error": "Workspace not found"})),
            LookupReplyMode::MismatchedSessionDelete => (
                404,
                json!({"_tag": "SessionNotFoundError", "sessionID": "other"}),
            ),
            LookupReplyMode::PlainForbidden => (403, json!({"error": "Forbidden"})),
            LookupReplyMode::LocatedElsewhere => (
                403,
                json!({
                    "error": "Session does not belong to workspace",
                    "reason": "session_located_elsewhere"
                }),
            ),
        };
        request.reply(status, body).await;

        let lookup = ui.entries[0].idle_markers.parent_lookup.as_mut().unwrap();
        let reply = wait(lookup.reply.recv()).await.unwrap();
        let (out, rx) = bounded(1);
        assert!(out.try_send(reply).is_ok());
        lookup.reply = rx;

        poll(&mut s, &mut ui, 3.0, &mut rune::Tx::default());
        let expected_after_lookup = !matches!(mode, LookupReplyMode::Deleted);
        assert_eq!(
            ui.entries[0].idle_markers.has_pending_input_for(sid),
            expected_after_lookup
        );
        assert!(ui.entries[1].idle_markers.has_pending_input_for(sid));
        if matches!(mode, LookupReplyMode::LocatedElsewhere) {
            assert!(
                ui.entries[0].idle_markers.parent_lookup.is_none(),
                "403 session_located_elsewhere must not keep repeating denied lookups"
            );
        }

        // Covering only the parent worktree `/wt` must retain `/wt/sub` requests.
        queue_pending_hydration(&mut ui.entries[0], empty_directory_scan("/wt"));
        poll(&mut s, &mut ui, 3.1, &mut rune::Tx::default());
        assert_eq!(
            ui.entries[0].idle_markers.has_pending_input_for(sid),
            expected_after_lookup
        );

        // Exact directory coverage `/wt/sub` retires the direct request on server "a"
        // without disturbing server "b".
        queue_pending_hydration(&mut ui.entries[0], empty_directory_scan("/wt/sub"));
        poll(&mut s, &mut ui, 4.0, &mut rune::Tx::default());
        assert!(!ui.entries[0].idle_markers.has_pending_input_for(sid));
        assert!(ui.entries[1].idle_markers.has_pending_input_for(sid));
    });
}

#[test]
fn subproject_direct_permission_survives_located_elsewhere_until_exact_coverage() {
    assert_subproject_direct_request_lookup(false, LookupReplyMode::LocatedElsewhere);
}

#[test]
fn subproject_direct_form_survives_located_elsewhere_until_exact_coverage() {
    assert_subproject_direct_request_lookup(true, LookupReplyMode::LocatedElsewhere);
}

#[test]
fn subproject_direct_lookup_distinguishes_verified_deletion_from_unqualified_errors() {
    assert_subproject_direct_request_lookup(true, LookupReplyMode::MissingWorkspace);
    assert_subproject_direct_request_lookup(false, LookupReplyMode::MismatchedSessionDelete);
    for form in [true, false] {
        assert_subproject_direct_request_lookup(form, LookupReplyMode::Deleted);
        assert_subproject_direct_request_lookup(form, LookupReplyMode::LateHintBeforeDelete);
        assert_subproject_direct_request_lookup(form, LookupReplyMode::PlainForbidden);
    }
}

#[derive(Clone, Copy)]
enum ColdCloseMode {
    Own,
    ParkedCache,
    WrongSession,
    WrongWorkspace,
    AlreadyCovered,
    NewerHintDirectory,
}

fn assert_cold_close_before_inventories(form: bool, mode: ColdCloseMode) {
    crate::platform::block_on(async {
        let http = attested_http("a").await;
        let other_server = attested_http("b").await.backend;
        let mut s = crate::init();
        let mut ui = Ui::new();
        ui.entries = vec![
            attested_tab("n", "/repo/sub", &http.backend),
            attested_tab("p", "/repo", &http.backend),
            attested_tab("z", "/repo", &other_server),
        ];

        let project = ui.entries[0].project.clone().unwrap();
        let client = http.backend.clone();
        let task = tokio::spawn(async move {
            client
                .bind_session_placed(&project, "ses_child", false)
                .await
        });
        let req = http.accept().await;
        assert!(
            req.header
                .contains("/workspaces/n/instance/api/session/ses_child")
        );
        req.reply(
            200,
            json!({
                "data": {
                    "id": "ses_child",
                    "location": {"directory": "/wt/sub"},
                    "listWorktreeSlug": "linked",
                    "time": {"updated": 5}
                }
            }),
        )
        .await;
        let (mut bound, _, _) = wait(task).await.unwrap().unwrap();
        assert_eq!(bound.session_directory.as_deref(), Some("/wt/sub"));
        assert_eq!(bound.client.session_directory("n", "ses_child"), None);
        match mode {
            ColdCloseMode::WrongSession => bound.session = "unrelated".into(),
            ColdCloseMode::WrongWorkspace => bound.workspace = "unrelated".into(),
            _ => {}
        }
        ui.entries[0].binding = Some(bound);
        if let Tab::Workspace(w) = &mut ui.entries[0].saved {
            w.active_session_id = Some("ses_child".into());
        }
        // Neither child nor parent on server "a" has worktree inventory yet, while
        // server "b" already owns `/wt` and must still never receive server "a"'s request.
        ui.entries[0].owned_directories = None;
        ui.entries[1].owned_directories = None;
        ui.entries[2]
            .owned_directories
            .as_mut()
            .unwrap()
            .1
            .insert(exact_key("/wt").unwrap());

        let mut agent = AgentUi::new(AgentHandle::test_for_session("ses_child"));
        if form {
            agent.test_apply_forms(vec![Form {
                id: "q".into(),
                title: "Q".into(),
                fields: vec![],
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: FormOwner::Session,
            }]);
        } else {
            agent.apply_permissions(Some(vec![Permission {
                id: "p0".into(),
                session_id: "ses_child".into(),
                action: "read".into(),
                resources: vec!["a.rs".into()],
                message: String::new(),
                tool: None,
                diff: None,
                save: vec!["*".into()],
                can_save: true,
                supported: true,
                detail: None,
                review_v2: false,
            }]));
        }
        s.agent = Some(agent);
        if matches!(mode, ColdCloseMode::ParkedCache) {
            ui.entries[0].cache = Some(Cache::park_for_test(&mut s));
            ui.active = 1;
        }
        if matches!(mode, ColdCloseMode::AlreadyCovered) {
            queue_pending_hydration(&mut ui.entries[1], empty_directory_scan("/wt/sub"));
        }

        poll(&mut s, &mut ui, 1.0, &mut rune::Tx::default());
        assert!(
            ui.entries[0]
                .idle_markers
                .has_pending_input_for("ses_child")
        );
        if matches!(mode, ColdCloseMode::NewerHintDirectory) {
            apply_hints(
                &mut ui,
                &mut s,
                0,
                0,
                [activity_hint(
                    "n",
                    "ses_child",
                    "/repo/sub",
                    SessionActivityKind::FormCreated("q".into()),
                )]
                .into(),
                1.1,
                false,
            );
            share_pending(&mut ui.entries, true, 1.1, false);
        }

        // Close the sub-project tab before worktree inventories arrive on the parent.
        ui.entries.remove(0);
        s.agent = None;
        ui.active = 0;
        ui.entries[0].owned_directories = Some((
            "p".into(),
            ["/repo", "/wt"].into_iter().filter_map(exact_key).collect(),
        ));
        share_pending(&mut ui.entries, true, 2.0, false);

        let should_relay = matches!(
            mode,
            ColdCloseMode::Own | ColdCloseMode::ParkedCache | ColdCloseMode::NewerHintDirectory
        );
        assert!(
            !ui.entries[1]
                .idle_markers
                .has_pending_input_for("ses_child"),
            "different attested server must never receive relayed requests"
        );
        assert_eq!(
            ui.entries[0]
                .idle_markers
                .has_pending_input_for("ses_child"),
            should_relay
        );

        let unrelated_dir = if matches!(mode, ColdCloseMode::NewerHintDirectory) {
            "/wt/sub"
        } else {
            "/repo/sub"
        };
        ui.entries[0].idle_markers.apply_pending_snapshot(
            &empty_directory_scan(unrelated_dir),
            pending_observation(),
            3.0,
            false,
        );
        assert_eq!(
            ui.entries[0]
                .idle_markers
                .has_pending_input_for("ses_child"),
            should_relay,
            "unrelated directory scan must not clear relayed request"
        );

        let exact_dir = if matches!(mode, ColdCloseMode::NewerHintDirectory) {
            "/repo/sub"
        } else {
            "/wt/sub"
        };
        ui.entries[0].idle_markers.apply_pending_snapshot(
            &empty_directory_scan(exact_dir),
            pending_observation(),
            4.0,
            false,
        );
        assert!(
            !ui.entries[0]
                .idle_markers
                .has_pending_input_for("ses_child")
        );
    });
}

#[test]
fn cold_close_before_inventories_relays_attested_placed_form_and_permission_only_on_same_server() {
    assert_cold_close_before_inventories(true, ColdCloseMode::Own);
    assert_cold_close_before_inventories(false, ColdCloseMode::Own);
    assert_cold_close_before_inventories(true, ColdCloseMode::ParkedCache);
}

#[test]
fn cold_close_before_inventories_respects_placement_identity_coverage_and_newer_directory() {
    for mode in [
        ColdCloseMode::WrongSession,
        ColdCloseMode::WrongWorkspace,
        ColdCloseMode::AlreadyCovered,
        ColdCloseMode::NewerHintDirectory,
    ] {
        assert_cold_close_before_inventories(true, mode);
    }
}
