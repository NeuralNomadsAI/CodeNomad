use super::{
    View, open_from_push, poll,
    tests::{agent_msg, desktop_runtime, make_thread},
    view,
};
use codenomad_client::{
    direct::MessageKind,
    push::{PushAlertKind, PushRouteTarget},
    runtime::Instant,
};

/// The route of a "Needs input" alert.
fn tap(directory: &str) -> PushRouteTarget {
    PushRouteTarget {
        kind: PushAlertKind::NeedsInput,
        thread_id: None,
        workspace_id: None,
        session_id: Some("ses_push".into()),
        directory: Some(directory.into()),
    }
}

/// The tabs are restored: until then an alert waits.
fn restored_runtime() -> rune::Runtime<crate::State> {
    let mut rt = desktop_runtime((1100.0, 800.0));
    rt.state.workspace.as_mut().unwrap().mark_ready();
    rt
}

#[test]
fn an_alert_waits_thirty_seconds_at_most_for_its_project() {
    let mut rt = restored_runtime();
    rt.update(|s, tx| {
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        // The tab is there, its project is not restored yet.
        s.screen.launcher_mut().unwrap().project = None;
        open_from_push(s, tap(&project.path), tx);
        poll(s, tx);
        assert!(s.shell.direct.push_conversation.is_some());
        assert!(!s.screen.launcher().unwrap().pending);
        s.screen.launcher_mut().unwrap().project = Some(project);
        poll(s, tx);
        assert!(s.screen.launcher().unwrap().pending);
        assert!(s.shell.direct.push_conversation.is_none());
    });
    // Too late: nothing moves, and nothing is shown.
    let mut rt = restored_runtime();
    rt.update(|s, tx| {
        let path = s.screen.launcher().unwrap().project.clone().unwrap().path;
        open_from_push(s, tap(&path), tx);
        s.shell.direct.push_conversation.as_mut().unwrap().until = Instant::now();
        poll(s, tx);
        assert!(s.shell.direct.push_conversation.is_none());
        assert!(!s.screen.launcher().unwrap().pending);
        assert!(!crate::shell::notifications::history_open(s));
    });
}

#[test]
fn a_thread_link_to_the_servers_computer_opens_in_its_conversations_preview() {
    let mut rt = restored_runtime();
    rt.update(|s, tx| {
        let launcher = s.screen.launcher_mut().unwrap();
        let path = launcher.project.clone().unwrap().path;
        launcher.connection =
            Some(crate::backend::Backend::unauthenticated("https://office.test/").unwrap());
        let mut thread = make_thread("dth_1", "Chat", 0, vec![]);
        thread.target.directory = path.clone();
        thread.target.session_id = "ses_thread".into();
        s.shell.direct.details.insert("dth_1".into(), thread);
        s.shell.direct.view = View::Thread("dth_1".into());
        s.shell.direct.opened = true;

        super::follow_link(s, "https://example.org/", true, tx);
        assert!(s.shell.direct.opened);
        s.shell.direct.push_tapped = Some(Instant::now() - std::time::Duration::from_secs(60));
        super::follow_link(s, "http://localhost:4100/shop", false, tx);
        assert!(!s.shell.direct.opened);
        let goal = s.shell.direct.push_conversation.as_ref().unwrap();
        assert!(goal.until > Instant::now());
        assert_eq!(
            goal.link,
            Some(("http://localhost:4100/shop".into(), false))
        );
        assert_eq!(
            (&goal.directory, goal.session.as_str()),
            (&path, "ses_thread")
        );
    });
}

#[test]
fn an_alert_without_a_thread_goes_to_its_conversation() {
    // The project has a tab: the conversation gets selected.
    let mut rt = restored_runtime();
    rt.update(|s, tx| {
        let path = s.screen.launcher().unwrap().project.clone().unwrap().path;
        open_from_push(s, tap(&path), tx);
        poll(s, tx);
        assert!(s.screen.launcher().unwrap().pending);
    });
    // No tab has it: its folder gets opened.
    let mut rt = restored_runtime();
    rt.update(|s, tx| {
        open_from_push(s, tap("/elsewhere/project"), tx);
        poll(s, tx);
        let launcher = s.screen.launcher().unwrap();
        assert_eq!(launcher.folder.text, "/elsewhere/project");
        assert!(launcher.pending);
        // The opening failed: the alert leads to the history, and the jump is over.
        s.screen.launcher_mut().unwrap().pending = false;
        poll(s, tx);
        assert!(crate::shell::notifications::history_open(s));
        assert!(s.shell.direct.push_conversation.is_none());
    });
}

#[test]
fn push_route_target_opens_direct_thread_and_ignores_expired_or_stale_tokens() {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let thread = make_thread(
        "dth_push_1",
        "Push target",
        1,
        vec![agent_msg(
            "dth_push_1",
            "dmsg_p1",
            MessageKind::Update,
            "Deploy ready",
            vec![],
            None,
        )],
    );

    // 1. Resolved DirectMessage route opens Direct straight into the target thread.
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        let generation = s.shell.direct.generation;
        let (out, rx) = codenomad_client::bounded(1);
        out.try_send(Ok(Some(PushRouteTarget {
            kind: PushAlertKind::DirectMessage,
            thread_id: Some("dth_push_1".into()),
            workspace_id: None,
            session_id: None,
            directory: None,
        })))
        .unwrap();
        s.shell.direct.push_route_in_flight = Some((generation, rx));
        poll(s, tx);
        assert!(s.shell.direct.opened);
        assert_eq!(s.shell.direct.view, View::Thread("dth_push_1".into()));
    });

    // 2. Expired (Ok(None)) route token drops cleanly without re-queuing or closing current UI.
    rt.update(|s, tx| {
        view::close(s, tx);
        let generation = s.shell.direct.generation;
        let (out, rx) = codenomad_client::bounded(1);
        out.try_send(Ok(None)).unwrap();
        s.shell.direct.push_route_in_flight = Some((generation, rx));
        poll(s, tx);
        assert!(!s.shell.direct.opened);
        assert!(s.shell.direct.pending_push_route.is_none());
        assert!(s.shell.direct.push_route_in_flight.is_none());
    });

    // 3. Opening from push closes the web settings overlay so the Direct thread is visible,
    //    and pairing loss clears queued/in-flight push routes.
    rt.update(|s, tx| {
        crate::settings::set_web_shown_for_test(s, true);
        s.shell.direct.pending_push_route = Some("rtok_0123456789abcdef_pending".into());
        crate::chat::events::connection::on_pairing_lost(s);
        assert!(s.shell.direct.pending_push_route.is_none());
        assert!(s.shell.direct.push_route_in_flight.is_none());

        open_from_push(
            s,
            PushRouteTarget {
                kind: PushAlertKind::DirectMessage,
                thread_id: Some("dth_push_1".into()),
                workspace_id: None,
                session_id: None,
                directory: None,
            },
            tx,
        );
        assert!(!crate::settings::web_shown_for_test(s));
        assert!(s.shell.direct.opened);
        assert_eq!(s.shell.direct.view, View::Thread("dth_push_1".into()));

        // 4. Non-thread push route (SessionDone without thread_id) closes Direct drawer so
        //    Notification History is not obscured behind it.
        open_from_push(
            s,
            PushRouteTarget {
                kind: PushAlertKind::SessionDone,
                thread_id: None,
                workspace_id: None,
                session_id: Some("ses_1".into()),
                directory: None,
            },
            tx,
        );
        assert!(!s.shell.direct.opened);
        assert!(crate::shell::notifications::history_open(s));

        // 5. Resolving a push route for an uncached thread dispatches list + thread fetches
        //    on the same poll() tick (does not stall on loading).
        s.shell.direct.list_in_flight = None;
        s.shell.direct.thread_in_flight = None;
        s.shell.direct.list_dirty = false;
        s.shell.direct.thread_dirty = None;
        let generation = s.shell.direct.generation;
        let (out, rx) = codenomad_client::bounded(1);
        out.try_send(Ok(Some(PushRouteTarget {
            kind: PushAlertKind::DirectMessage,
            thread_id: Some("dth_uncached".into()),
            workspace_id: None,
            session_id: None,
            directory: None,
        })))
        .unwrap();
        s.shell.direct.push_route_in_flight = Some((generation, rx));
        poll(s, tx);
        assert!(s.shell.direct.opened);
        assert_eq!(s.shell.direct.view, View::Thread("dth_uncached".into()));
        assert!(
            s.shell.direct.list_in_flight.is_some(),
            "uncached push thread must dispatch inbox refresh on the same poll tick"
        );
        assert_eq!(
            s.shell
                .direct
                .thread_in_flight
                .as_ref()
                .map(|flight| flight.thread_id.as_str()),
            Some("dth_uncached"),
            "uncached push thread must dispatch thread fetch on the same poll tick"
        );
        s.shell.direct.list_in_flight = None;
        s.shell.direct.thread_in_flight = None;

        // 6. Disconnecting to None clears pending_push_route so it never leaks to a later host.
        s.shell.direct.pending_push_route = Some("rtok_0123456789abcdef_disconnect".into());
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = None;
        }
        s.settings.shared.borrow_mut().bind(None);
        poll(s, tx);
        assert!(s.shell.direct.bound.is_none());
        assert!(s.shell.direct.pending_push_route.is_none());
    });
}
