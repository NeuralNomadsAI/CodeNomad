use super::super::*;

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn session_new_resolves_authoritative_directory_and_honors_placement_hold() {
    use crate::files::test_http::Http as Fixture;
    crate::platform::block_on(async {
        let http = Fixture::new().await;
        let mut s = workspace_state(1);
        let project = Project {
            id: "proj-1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(http.backend.clone());
        l.project = Some(project.clone());
        workspace::opened(&mut s, &project);
        let bound = Backend {
            workspace: "proj-1".into(),
            session: "s-linked".into(),
            ..http.backend.clone()
        };
        workspace::bound(&mut s, &bound);
        crate::git::connected_placed(&mut s, &bound, "wt-a");
        let hold = crate::git::PlacementHold {
            members: std::collections::HashSet::from(["s-linked".into()]),
            answered: true,
        };
        crate::git::hold_placement(&mut s, hold.clone());
        let mut rt = project_runtime(s);

        // Unconfirmed worktree move hold blocks session-new.
        send_key(&mut rt, Key::Command('n'), session_new_mods());
        assert!(!rt.state.screen.launcher().unwrap().pending);

        // Once released, Ready session-new queries the active session's authoritative directory
        // so an in-flight move from wt-a to /repo-moved creates in /repo-moved.
        crate::git::release_placement(&mut rt.state, &bound.base, &hold);
        assert!(matches!(
            crate::git::session_directory(&rt.state),
            crate::git::SessionDirectory::ResolveSession(ref id) if id == "s-linked"
        ));
        send_key(&mut rt, Key::Command('n'), session_new_mods());
        assert!(rt.state.screen.launcher().unwrap().pending);

        let mut saw_lookup = false;
        let mut saw_create = false;
        let mut saw_bind = false;
        while !(saw_lookup && saw_create && saw_bind) {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/proj-1/instance/api/session/s-linked ")
            {
                saw_lookup = true;
                req.reply(
                    200,
                    json!({"data":{"id":"s-linked","title":"","listWorktreeSlug":"wt-b","location":{"directory":"/repo-moved"}}}),
                )
                .await;
            } else if req.header.starts_with(
                "POST /workspaces/proj-1/instance/api/session?directory=%2Frepo-moved ",
            ) {
                assert!(saw_lookup);
                assert_eq!(req.body["location"]["directory"], json!("/repo-moved"));
                saw_create = true;
                req.reply(
                    200,
                    json!({"data":{"id":"new-linked","title":"","location":{"directory":"/repo-moved"}}}),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /workspaces/proj-1/instance/api/session/new-linked ")
            {
                saw_bind = true;
                req.reply(
                    200,
                    json!({"data":{"id":"new-linked","title":"","listWorktreeSlug":"wt-b","location":{"directory":"/repo-moved"}}}),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/proj-1/worktrees ")
            {
                req.reply(
                    200,
                    json!({"worktrees":[
                        {"slug":"root","directory":"/repo","isRoot":true,"nestedFolderMissing":false},
                        {"slug":"wt-b","directory":"/repo-alias","serviceDirectory":"/repo-moved","isRoot":false,"nestedFolderMissing":false}
                    ]}),
                )
                .await;
            } else {
                req.reply(404, json!({})).await;
            }
        }
        for _ in 0..300 {
            let mut done = false;
            rt.update(|s, tx| done = crate::launcher::poll(s, tx));
            if done {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
        settle(&mut rt);
        assert_eq!(workspace::active_session(&rt.state), Some("new-linked"));
    });
}
