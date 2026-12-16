use super::*;
use crate::{Phase, transport::Event};

#[cfg(not(target_arch = "wasm32"))]
mod relay_rotation {
    use super::*;
    use crate::{files::test_http::Http, launcher::saved_server};
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};

    async fn relay(http: &Http, generation: &str) -> (RemoteServerProfile, Backend) {
        let host = http.backend.clone();
        let task = tokio::spawn(async move {
            let profile = serde_json::from_value(serde_json::json!({
                "id":"a", "baseUrl":"https://synthetic.example", "name":"test"
            }))
            .unwrap();
            let backend = admit_profile(&host, &profile).await.unwrap();
            (profile, backend)
        });
        let request = http.accept().await;
        assert!(request.header.starts_with("GET /api/backends/a/api/meta "));
        let body = br#"{"apiContract":1,"serverId":"remote"}"#;
        let header = format!(
            "HTTP/1.1 200 OK\r\nx-codenomad-backend-authority: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            generation.repeat(43),
            body.len()
        );
        request.send(&header, body).await;
        task.await.unwrap()
    }

    enum Return {
        Direct,
        ViaHome,
        Temporary,
    }

    fn return_to_project(route: Return, generation: &str) {
        platform::block_on(async {
            let http = Http::new().await;
            let (profile, old) = relay(&http, "a").await;
            let (_, new) = relay(&http, generation).await;
            let mut s = crate::init();
            let mut launcher = crate::launcher::Launcher::fixture();
            launcher.server_id = Some("home".into());
            launcher.connection = Some(http.backend.clone());
            let selection =
                saved_server::Selection::fixture_connected(profile, old.clone(), "remote".into());
            saved_server::activate(&mut launcher, Some(selection.clone()));
            let temporary = matches!(route, Return::Temporary);
            let project = Project {
                id: "owned".into(),
                path: "/fixture".into(),
                temporary,
            };
            launcher.project = Some(project.clone());
            s.screen = crate::Screen::Launcher(Box::new(launcher));
            let mut ui = Ui::new();
            ui.fixture_ready();
            s.workspace = Some(ui);
            opened(&mut s, &project);
            let mut rt =
                rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));
            rt.update(|s, tx| {
                if temporary {
                    let stashed = stash_for_discard(s, "tab-0", None, tx).unwrap();
                    s.temporary.fixture_stash(stashed);
                } else {
                    new_tab(s, tx);
                }
                let l = s.screen.launcher_mut().unwrap();
                saved_server::activate(l, Some(selection));
                assert!(l.project.is_none() && !l.authentication_required);
                crate::launcher::apply_connected_for_test(s, new.clone(), "remote".into(), tx);
                if matches!(route, Return::ViaHome) {
                    saved_server::back(s, tx);
                    assert_eq!(
                        s.screen.launcher().unwrap().server_id.as_deref(),
                        Some("home")
                    );
                }
                if temporary {
                    crate::shell::temporary::poll(s, tx);
                } else {
                    select(s, "tab-0", tx);
                }
                let l = s.screen.launcher().unwrap();
                assert_eq!(l.project.as_ref().unwrap().id, "owned");
                let expected = if generation == "a" { &old } else { &new };
                assert!(
                    l.connection
                        .as_ref()
                        .unwrap()
                        .client
                        .same_connection(&expected.client)
                );
            });
        });
    }

    #[test]
    fn returning_to_a_project_uses_the_renewed_connection() {
        return_to_project(Return::Direct, "b");
    }

    #[test]
    fn returning_via_home_uses_the_renewed_connection() {
        return_to_project(Return::ViaHome, "b");
    }

    #[test]
    fn browsing_the_same_generation_keeps_the_project_connection() {
        return_to_project(Return::Direct, "a");
    }

    #[test]
    fn restoring_a_displaced_temporary_uses_the_renewed_connection() {
        return_to_project(Return::Temporary, "b");
    }

    #[test]
    fn failed_in_flight_cancellation_retries_the_same_request_on_the_new_relay() {
        platform::block_on(async {
            let http = Http::new().await;
            let (_, old) = relay(&http, "a").await;
            let (_, new) = relay(&http, "b").await;
            let owner = crate::workspace::opening::Openings::default();
            drop(owner.begin(old, "tab-0").unwrap());
            let first = http.accept().await;
            assert!(
                first
                    .header
                    .starts_with("POST /api/backends/a/api/workspaces/creation/cancel ")
            );
            let body = first.body.clone();
            owner.retry_cleanup(Some(&new));
            first.reply(503, serde_json::Value::Null).await;
            let retry = http.accept().await;
            assert_eq!(retry.body, body);
            assert!(retry.header.contains(&"b".repeat(43)));
            retry.reply(204, serde_json::Value::Null).await;
            crate::files::test_http::wait(async {
                while !owner.settled() {
                    tokio::task::yield_now().await;
                }
            })
            .await;
            assert!(owner.pending().is_empty());
        });
    }
}

#[test]
fn inactive_prompt_rejection_is_saved_before_closing_its_tab() {
    let mut state = crate::init();
    let mut launcher = crate::launcher::Launcher::fixture();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "first".into();
    launcher.connection = Some(backend.clone());
    state.screen = crate::Screen::Chat {
        launcher: Some(Box::new(launcher)),
    };
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(Workspace {
        backend_id: None,
        server_id: None,
        folder: "/fixture".into(),
        project_name: None,
        temporary: false,
        occurrence: 0,
        workspace_id: None,
        active_session_id: Some("first".into()),
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    });
    ui.entries[0].binding = Some(backend.clone());
    ui.entries.push(entry("tab-1".into(), Tab::Blank));
    let (out, incoming) = codenomad_client::bounded(2);
    state.incoming = Some(incoming);
    let (commands, sent) = codenomad_client::bounded(1);
    state.commands = Some(commands);
    state.draft = TextEdit::new("preserve this");
    state.phase = Phase::Streaming;
    state.workspace = Some(ui);
    let mut runtime = rune::Runtime::new(
        state,
        crate::view,
        (1000.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    runtime.update(|s, tx| {
        crate::composer::send(s, tx, false);
        select(s, "tab-1", tx);
    });
    let Ok(crate::transport::Command::Prompt(prompt)) = sent.try_recv() else {
        panic!("expected the sent prompt");
    };
    out.try_send(Event::PromptAcknowledged {
        attempted: prompt.id.unwrap(),
        outcome: crate::transport::PromptOutcome::Rejected,
    })
    .unwrap();
    out.try_send(Event::authentication_required(backend))
        .unwrap();
    runtime.update(|s, tx| {
        poll(s, 0.0, tx);
        close(s, "tab-0", tx);
        let ui = s.workspace.as_ref().unwrap();
        assert_eq!(ui.active_key(), "tab-1");
        assert_eq!(
            ui.closed[0].drafts.get("first").map(String::as_str),
            Some("preserve this")
        );
    });
}
