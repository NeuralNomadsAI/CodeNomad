//! Native qualification entry points, enabled exclusively by `test-support`.
mod composer_attachments;
mod controls;
mod e2e_journey;
mod files_document;
mod files_reader;
mod files_state;
mod git_panel;
pub(crate) mod git_scene;
mod latency;
mod launcher;
mod live_controls;
mod native_store;
mod native_transport;
mod owned_startup;
mod pending_live;
mod pending_open;
mod real_history;
mod recovery;
mod session_transport;
mod slash;
#[cfg(all(test, target_os = "windows"))]
mod titlebar_locale;
mod window_restore;
mod workspaces;

#[cfg(test)]
mod isolated_probe_contract {
    use super::{controls, e2e_journey as journey, launcher, native_store, real_history};
    use crate::{Event, Phase, State, files::test_http::Http, platform::block_on, workspace};
    use rune::{Env, Runtime};
    use serde_json::json;

    fn runtime(s: State) -> Runtime<State> {
        let mut rt = Runtime::new(s, crate::view, (1400., 900.), Env::new(false, 1.));
        for _ in 0..12 {
            rt.frame(1. / 60.);
        }
        rt
    }

    #[test]
    fn real_history_counter() {
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        let (mut reader, _lane) = crate::chat::reader::Reader::open();
        reader.install(false);
        s.reader = Some(reader);
        let (tx, rx) = codenomad_client::bounded(4);
        s.incoming = Some(rx);
        let mut counted = 0;
        real_history::count_reconnecting(&s, &mut counted);
        for event in [
            Event::ConnectionLost,
            Event::Reconnecting,
            Event::UpstreamReady,
        ] {
            tx.try_send(event).unwrap();
            crate::poll_chat(&mut s, 8);
            real_history::count_reconnecting(&s, &mut counted);
        }
        assert_eq!(counted, 2);
        assert!(!s.stream_offline && s.phase == Phase::Streaming);
    }

    #[test]
    fn controls_model_variant() {
        use crate::{agent::Job, agent_api::Action};
        let mut s = crate::init();
        s.phase = Phase::Ready;
        let (sender, _rx) = codenomad_client::bounded(8);
        s.commands = Some(sender);
        let (handle, jobs, _confirm) = crate::agent::Handle::test_with_jobs();
        let mut agent = crate::agent::Ui::new(handle);
        agent.fixture_ready();
        agent.models = crate::agent_api::models(&json!({"data":[
            {"id":"fixture-model","providerID":"other","name":"Synthetic model","enabled":true},
            {"id":"fixture-model","providerID":"fixture","name":"Synthetic model","enabled":true,
             "variants":[{"id":"slow"},{"id":"fast"}]}
        ]}))
        .unwrap();
        let target = json!({"id":"fixture-model","providerID":"fixture","variant":"fast"});
        agent.current = Some(agent.models[0].reference.clone());
        s.agent = Some(agent);
        let mut rt = runtime(s);
        super::window_restore::tap(&mut rt, "composer-model-selector");
        rt.update(|s, _| s.agent.as_mut().unwrap().fixture_ready());
        controls::pick_base(&mut rt, &target);
        let Some(Job::PickModel(model, _, _)) =
            std::iter::from_fn(|| jobs.try_recv().ok()).find(|job| !matches!(job, Job::Read(..)))
        else {
            panic!("expected a base model selection");
        };
        assert_eq!(model, json!({"id":"fixture-model","providerID":"fixture"}));
        rt.update(|s, _| {
            let agent = s.agent.as_mut().unwrap();
            agent.busy = false;
            agent.current = Some(model);
        });
        controls::pick_thinking(&mut rt, &target);
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Act(Action::Model(model), _)) if model == target)
        );
    }

    fn project(http: &Http) -> State {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(http.backend.clone());
        let project = l.project.as_mut().unwrap();
        project.id.clone_from(&http.backend.workspace);
        let project = project.clone();
        let mut ui = workspace::Ui::new();
        ui.mark_ready();
        s.workspace = Some(ui);
        workspace::opened(&mut s, &project);
        crate::shell::session_actions::fixture_favorites(&mut s, &[]);
        s
    }

    #[test]
    fn journey_title() {
        let http = block_on(Http::new());
        let mut s = project(&http);
        s.show_launcher();
        s.screen.launcher_mut().unwrap().sessions.clear();
        let mut rt = runtime(s);
        journey::create(&mut rt);
        block_on(async {
            let agent = http.accept().await;
            assert!(
                agent
                    .header
                    .starts_with("GET /workspaces/owned/instance/api/agent")
            );
            agent
                .reply(
                    200,
                    json!({"data":[{"model":{"id":"m","providerID":"fixture"}}]}),
                )
                .await;
            let create = http.accept().await;
            assert!(
                create
                    .header
                    .starts_with("POST /workspaces/owned/instance/api/session ")
            );
            assert_eq!(create.body["location"]["directory"], "/repo");
            assert!(create.body.get("title").is_none());
            let created = json!({"data":{"id":"session","title":"Fixture conversation","location":{"directory":"/repo"}}});
            create.reply(200, created.clone()).await;
            let verify = http.accept().await;
            assert!(
                verify
                    .header
                    .starts_with("GET /workspaces/owned/instance/api/session/session ")
            );
            verify.reply(200, created).await;
        });

        // Bind the confirmed row without starting a conversation transport.
        let mut s = project(&http);
        workspace::bound(&mut s, &http.backend);
        let mut rt = runtime(s);
        rt.poll = Some(|s, _, tx| crate::shell::session_actions::poll(s, tx));
        journey::rename(&mut rt, "session");
        block_on(async {
            let patch = http.accept().await;
            assert!(
                patch
                    .header
                    .starts_with("PATCH /workspaces/owned/instance/api/session/session ")
            );
            assert_eq!(patch.body, json!({"title":journey::TITLE}));
            patch.reply(204, json!(null)).await;
        });
        super::window_restore::wait(&mut rt, "confirmed rename", |s| {
            s.chat_title == journey::TITLE
        });
        assert!(journey::titled(&rt, "session"));
        assert!(!journey::titled(&rt, "other"));
    }

    #[test]
    fn launcher_second_page() {
        let http = block_on(Http::new());
        let mut s = project(&http);
        s.show_launcher();
        s.screen.launcher_mut().unwrap().next = Some("page2".into());
        let mut rt = runtime(s);
        rt.poll = Some(|s, _, tx| crate::shell::session_actions::poll(s, tx));
        rt.frame(1. / 60.);
        assert!(crate::shell::session_actions::is_auto_paging(&rt.state));
        block_on(async {
            let page = http.accept().await;
            assert!(page.header.contains("cursor=page2"));
            let second = json!({
                "id":"ses_another","title":"Second","location":{"directory":"/repo"},
                "time":{"created":100,"updated":100}
            });
            page.reply(200, json!({"data":[second],"cursor":{}})).await;
        });
        launcher::wait_session(&mut rt, "ses_another");
        assert!(rt.find("session-session").is_some());
        assert!(rt.find("session-ses_another").is_some());
        assert_eq!(rt.state.screen.launcher().unwrap().sessions.len(), 2);
    }

    #[test]
    fn native_store_older() {
        use crate::transport::{Command, HistoryEdge};
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        s.can_older = true;
        s.messages = (400..600)
            .map(|i| {
                let row = json!({"id":format!("msg_{i}"),"type":"user","text":format!("Archive de test {i}")});
                crate::history::decode_message(&row).unwrap().into()
            })
            .collect();
        let (out, commands) = codenomad_client::bounded(4);
        s.commands = Some(out);
        let mut rt = runtime(s);
        rt.poll = Some(crate::poll);
        let anchor = native_store::wheel_older(&mut rt);
        assert_eq!(anchor.0, "msg_400");
        assert!(
            matches!(commands.try_recv(), Ok(Command::Page(HistoryEdge::Before, ticket)) if !ticket.is_closed())
        );
        assert!(commands.try_recv().is_err());
        super::recovery::check_anchor(&rt, &anchor);
    }
}

fn nodes(tree: &rune::rune_json::Value) -> impl Iterator<Item = &rune::rune_json::Value> {
    let mut pending = vec![tree];
    std::iter::from_fn(move || {
        let node = pending.pop()?;
        pending.extend(node["children"].as_array().into_iter().flatten());
        Some(node)
    })
}

fn in_fragment(path: &str, message: &str, ordinal: usize) -> bool {
    let row = format!("/history/rows/{message}/");
    let fragment = format!("/fragment-{message}:{ordinal}/");
    path.find(&row)
        .is_some_and(|start| path[start + row.len() - 1..].contains(&fragment))
}

fn rendered_text(text: &str) -> String {
    // Markdown puts directional isolates around recognized inline code in a live tail.
    text.replace(['\u{2066}', '\u{2069}'], "")
}

/// Dispatch qualification CLI without entering the native window event loop.
pub fn dispatch() -> bool {
    let probes = [
        ("--probe-latency", latency::run as fn()),
        ("--probe-owned-startup", owned_startup::run as fn()),
        ("--probe-real-controls", live_controls::run),
        ("--probe-real-pending", pending_live::run),
        ("--probe-native-store", native_store::run),
        ("--probe-pending-open", pending_open::run),
        ("--probe-controls", controls::run),
        ("--probe-e2e-journey", e2e_journey::run),
        ("--probe-files-state", files_state::run),
        ("--probe-git-panel", git_panel::run),
        ("--probe-launcher", launcher::run),
        ("--probe-workspace-claims", workspaces::run),
        ("--probe-window-restore", window_restore::run),
        ("--probe-real-history", real_history::run),
        ("--probe-fresh", session_transport::fresh),
        ("--probe-recovery", recovery::run),
        ("--probe-suspend", recovery::suspend),
        ("--probe-contract", session_transport::contract),
        ("--probe-slash", slash::run),
        ("--probe-attachments", composer_attachments::run),
    ];
    let mut requested = std::env::args().filter(|arg| arg.starts_with("--probe-"));
    let probe = requested.next();
    let run = probe
        .as_deref()
        .and_then(|name| probes.iter().find(|(flag, _)| *flag == name));
    if requested.next().is_some() || (probe.is_some() && run.is_none()) {
        eprintln!("Expected one known qualification probe");
        std::process::exit(2);
    }
    if crate::platform::has_flag("--test-support-info") {
        let mut info = serde_json::json!({"testSupport":true,"nativeProbes":true});
        if let Some(name) = probe {
            info["probe"] = name.into();
        }
        println!("{info}");
        return true;
    }
    if let Some((_, run)) = run {
        run();
        return true;
    }
    false
}
