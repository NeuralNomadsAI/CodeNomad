//! What the person is using stays theirs when the local server is killed or replaced.
use super::reading_position::{assert_same_place, open_result, place, run};
use super::reconnect::{frame, open, opened};
use super::{Gates, SETTLE_DEADLINE, ux_fixture, ux_state};
use crate::{State, backend::Backend};
use rune::{Env, Key, Runtime};
use std::{sync::atomic::Ordering, time::Instant};

#[derive(Clone, Copy)]
pub(super) enum Server {
    /// The stream dropped; the same process answers again under a renewed sign-in.
    Same,
    /// A new process of the same installation: each folder gets a new ID.
    Replaced,
    /// Another installation answers on the address.
    Another,
    /// The same server again, where someone closed the project.
    Closed,
}

/// A conversation with a pending question on a local server, which `before` uses; the server then
/// changes, and `after` looks once the window settled.
fn reattaching(
    server: Server,
    before: impl FnOnce(&mut Runtime<State>, &Gates),
    after: impl FnOnce(&mut Runtime<State>),
) {
    asking(server, |gates| &gates.question, before, after);
}

type Asked = fn(&Gates) -> &std::sync::Arc<std::sync::atomic::AtomicBool>;

/// [`reattaching`], with `asked` pending in the conversation instead.
fn asking(
    server: Server,
    asked: Asked,
    before: impl FnOnce(&mut Runtime<State>, &Gates),
    after: impl FnOnce(&mut Runtime<State>),
) {
    crate::platform::block_on(async {
        let gates = Gates::default();
        asked(&gates).store(true, Ordering::SeqCst);
        let mut local = on_local_server(gates.clone()).await;
        before(&mut local.rt, &gates);
        reattach(&mut local, &gates, server, |_| {}).await;
        after(&mut local.rt);
    });
}

/// The window on a conversation of a local server.
pub(super) struct Local {
    pub(super) rt: Runtime<State>,
    pub(super) start: Instant,
    /// Has the host report another server, or a renewed sign-in with a replaced one.
    change: Box<dyn Fn(bool)>,
    backend: Backend,
    _server: codenomad_client::Receiver<()>,
    pub(super) frames: codenomad_client::Sender<serde_json::Value>,
    /// Where a replaced server listens.
    next_server: Option<(
        codenomad_client::Receiver<()>,
        codenomad_client::Sender<serde_json::Value>,
    )>,
}

pub(super) async fn on_local_server(gates: Gates) -> Local {
    let down = gates.down.clone();
    let restarted = gates.restarted.clone();
    let gone = gates.gone.clone();
    let (next, next_server, _next_frames) = ux_fixture(gates.clone()).await;
    let next = next.base.clone();
    let (backend, _server, frames) = ux_fixture(gates).await;
    backend.attest_server().await.unwrap();
    let (mut state, initial) = ux_state(&backend);
    let base = backend.base.clone();
    let host = crate::platform::LocalHost::fixture(move || {
        // The host answers once a server runs again.
        while down.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if gone.load(Ordering::SeqCst) {
            return crate::platform::ManagedRenewal::Unavailable;
        }
        let renewed = "renewed_session_token_012345678901234567890";
        // A new process listens on another port.
        let base = match restarted.load(Ordering::SeqCst) {
            true => &next,
            false => &base,
        };
        crate::platform::ManagedRenewal::Renewed(
            Backend::connect_with_session_cookie(base, "codenomad_session_test", renewed).unwrap(),
        )
    });
    let signals = host.signals();
    let change = Box::new(move |replaced| {
        signals.changed.store(true, Ordering::SeqCst);
        signals.replaced.store(replaced, Ordering::SeqCst);
    });
    let launcher = state.screen.launcher_mut().unwrap();
    launcher.server_id = Some("ux-switch-fixture".into());
    launcher.host = Some(host);
    let project = launcher.project.clone().unwrap();
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    state.workspace = Some(ui);
    crate::workspace::opened(&mut state, &project);
    crate::workspace::bound_with_adopt(&mut state, &initial, false);
    crate::git::connected_placed(&mut state, &initial, "root");
    crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
    let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
    let start = Instant::now();
    open(&mut rt, start, "ses-warm").await;
    for _ in 0..5 {
        frame(&mut rt, start).await;
    }

    Local {
        rt,
        start,
        change,
        backend,
        _server,
        frames,
        next_server: Some((next_server, _next_frames)),
    }
}

/// A frame, with the window still on screen: a blanked one forgets focus, menus and scroll.
async fn drawn(rt: &mut Runtime<State>, start: Instant, server: Server) {
    frame(rt, start).await;
    if matches!(server, Server::Same | Server::Replaced) {
        assert!(
            rt.find("preferences-bootstrap").is_none(),
            "the window blanked"
        );
    }
}

pub(super) async fn reattach(
    local: &mut Local,
    gates: &Gates,
    server: Server,
    meanwhile: impl FnOnce(&mut Runtime<State>),
) {
    let Local {
        rt,
        start,
        change,
        frames,
        _server,
        next_server,
        ..
    } = local;
    let start = *start;
    let former = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let replaced = matches!(server, Server::Replaced | Server::Another);
    gates
        .closed
        .store(matches!(server, Server::Closed), Ordering::SeqCst);
    gates.restarted.store(replaced, Ordering::SeqCst);
    gates
        .another
        .store(matches!(server, Server::Another), Ordering::SeqCst);
    let shown = crate::workspace::active_session(&rt.state).map(str::to_owned);
    let shown = shown.expect("no conversation on screen");
    // The server dies, and the window goes on without one for a while.
    gates.down.store(true, Ordering::SeqCst);
    frames.send(serde_json::json!({})).await.unwrap();
    if replaced && let Some((server, next_frames)) = next_server.take() {
        *_server = server;
        *frames = next_frames;
    }
    change(replaced);
    for _ in 0..100 {
        drawn(rt, start, server).await;
    }
    meanwhile(rt);
    gates.down.store(false, Ordering::SeqCst);
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        drawn(rt, start, server).await;
        let launcher = rt.state.screen.launcher().unwrap();
        let renewed = launcher
            .connection
            .as_ref()
            .is_some_and(|b| !b.client.same_connection(&former.client));
        let folder = launcher.project.as_ref().map(|p| p.id.as_str());
        let settled = match server {
            Server::Another => rt.state.screen.is_launcher(),
            Server::Same => renewed && folder == Some("owned"),
            Server::Replaced => renewed && folder == Some("reopened"),
            Server::Closed => renewed && rt.state.phase == crate::Phase::Failed,
        };
        if settled {
            break;
        }
        assert!(Instant::now() < deadline, "not reattached");
    }
    while matches!(server, Server::Same | Server::Replaced)
        && !gates.deleted.lock().unwrap().contains(&shown)
        && !(opened(rt, &shown) && rt.state.phase == crate::Phase::Ready)
    {
        assert!(Instant::now() < deadline, "the conversation was not bound");
        drawn(rt, start, server).await;
    }
    for _ in 0..10 {
        drawn(rt, start, server).await;
    }
}

fn type_text(rt: &mut Runtime<State>, text: &str) {
    rt.key(Key::Text(text.into()).into());
    rt.frame(1.0 / 60.0);
}

fn focused_path(rt: &mut Runtime<State>) -> Option<String> {
    let elements = rt.elements().into_iter();
    elements.filter(|e| e.focused).map(|e| e.path).next()
}

/// Types "ab" where `focus` puts the keyboard, reattaches, then types "X" after moving left once.
fn survives(server: Server, focus: fn(&mut Runtime<State>), read: fn(&State) -> String) {
    survives_asked(server, |gates| &gates.question, focus, read);
}

fn survives_asked(
    server: Server,
    asked: Asked,
    focus: fn(&mut Runtime<State>),
    read: fn(&State) -> String,
) {
    let typed_in = std::cell::RefCell::new(None);
    asking(
        server,
        asked,
        |rt, _| {
            focus(rt);
            rt.frame(1.0 / 60.0);
            type_text(rt, "a");
            type_text(rt, "b");
            rt.key(Key::Left.into());
            rt.frame(1.0 / 60.0);
            assert_eq!(read(&rt.state), "ab", "the field was not typed into");
            *typed_in.borrow_mut() = focused_path(rt);
        },
        |rt| {
            assert_eq!(read(&rt.state), "ab", "the text changed");
            assert_eq!(focused_path(rt), *typed_in.borrow(), "the keyboard moved");
            type_text(rt, "X");
            assert_eq!(read(&rt.state), "aXb", "the next character went elsewhere");
        },
    );
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

fn composer(rt: &mut Runtime<State>) {
    rt.update(|_, tx| tx.focus("composer", false));
}
fn draft(s: &State) -> String {
    s.draft.text.clone()
}
fn session_search(rt: &mut Runtime<State>) {
    click(rt, "session-search-toggle");
    click(rt, "session-search");
}
fn sessions_query(s: &State) -> String {
    s.screen.launcher().unwrap().search.text.clone()
}
fn palette(rt: &mut Runtime<State>) {
    rt.update(crate::shell::command_palette::open);
}
fn palette_query(s: &State) -> String {
    s.command_palette.query_text().to_owned()
}
fn history_search(rt: &mut Runtime<State>) {
    rt.update(crate::timeline::search::open);
}
fn history_query(s: &State) -> String {
    crate::timeline::search::query_text(s).to_owned()
}
fn file_search(rt: &mut Runtime<State>) {
    click(rt, "right-panel-tab-files");
    click(rt, "files-content-search-input");
}
fn file_query(s: &State) -> String {
    s.files.as_ref().unwrap().content_search.query.text.clone()
}
fn answer(rt: &mut Runtime<State>) {
    click(rt, "field-note");
}
fn answer_text(s: &State) -> String {
    let drafts = &s.agent.as_ref().unwrap().drafts;
    let draft = drafts.iter().find(|((form, _), _)| form == "frm_note");
    draft.map_or_else(String::new, |(_, d)| d.edit.text.clone())
}
fn reason(rt: &mut Runtime<State>) {
    click(rt, "reason-per_1");
}
fn reason_text(s: &State) -> String {
    let reasons = &s.agent.as_ref().unwrap().reasons;
    reasons
        .get("per_1")
        .map_or_else(String::new, |edit| edit.text.clone())
}
fn direct(rt: &mut Runtime<State>) {
    click(rt, "direct-inbox-toggle");
    // The list is read over the fixture's socket.
    let start = Instant::now();
    while rt.find("direct-thread-row-dth_a").is_none() {
        assert!(start.elapsed() < SETTLE_DEADLINE, "no Direct thread");
        std::thread::yield_now();
        rt.update_if(|s, tx| crate::poll(s, 1.0, tx));
        rt.frame(1.0 / 60.0);
    }
    click(rt, "direct-thread-row-dth_a");
    click(rt, rune_theme_codenomad::shell::direct::REPLY_INPUT_KEY);
}
fn direct_reply(s: &State) -> String {
    crate::shell::direct::draft_text(s)
}

fn commit_message(rt: &mut Runtime<State>) {
    click(rt, "right-panel-tab-files");
    rt.update(|s, _| crate::git::set_mode(s, crate::git::Mode::Changes));
    rt.frame(1.0 / 60.0);
    click(rt, "git-commit-message");
}
fn commit_text(s: &State) -> String {
    let ui = s.git.owner.as_ref();
    ui.map_or_else(String::new, |ui| ui.commit_message().to_owned())
}
fn file_editor(rt: &mut Runtime<State>) {
    click(rt, "right-panel-tab-files");
    rt.update(|s, _| s.files.as_mut().unwrap().open("notes.txt".into()));
    let start = Instant::now();
    while rt.find("file-editor").is_none() {
        assert!(start.elapsed() < SETTLE_DEADLINE, "no file editor");
        std::thread::yield_now();
        rt.update_if(|s, tx| crate::poll(s, 1.0, tx));
        rt.frame(1.0 / 60.0);
    }
    click(rt, "file-editor");
}
fn file_text(s: &State) -> String {
    let document = s.files.as_ref().map(|ui| &ui.document);
    document.map_or_else(String::new, |d| d.edit().text.clone())
}
fn model_picker(rt: &mut Runtime<State>) {
    click(rt, "composer-model-selector");
}
fn model_query(s: &State) -> String {
    s.agent.as_ref().unwrap().search.text.clone()
}
fn agent_picker(rt: &mut Runtime<State>) {
    click(rt, "composer-agent-selector");
}
fn agent_query(s: &State) -> String {
    s.composer.agent_search.text.clone()
}

#[test]
fn the_commit_message_stays_as_typed() {
    survives_both(commit_message, commit_text);
}

#[test]
fn the_file_editor_stays_open() {
    survives_both(file_editor, file_text);
}

#[test]
fn a_setting_being_typed_stays() {
    for server in [Server::Replaced, Server::Same] {
        let window = std::cell::RefCell::new(None);
        let typed = std::cell::RefCell::new(None);
        reattaching(
            server,
            |rt, _| {
                let mut settings = crate::settings::FixtureWindow::open(&rt.state);
                settings.focus("font-family-ui");
                for key in [Key::Text("a".into()), Key::Text("b".into()), Key::Left] {
                    settings.key(key);
                }
                *typed.borrow_mut() = settings.focused();
                *window.borrow_mut() = Some(settings);
            },
            |_| {
                let mut settings = window.borrow_mut().take().unwrap();
                settings.frame();
                let field = typed.borrow().clone().expect("no font field");
                assert_eq!(
                    field.1.as_deref(),
                    Some("ab"),
                    "the field was not typed into"
                );
                assert_eq!(settings.focused(), Some(field.clone()), "the field changed");
                settings.key(Key::Text("X".into()));
                let next = settings.focused().expect("the keyboard left");
                assert_eq!(next, (field.0, Some("aXb".into())));
            },
        );
    }
}

#[test]
fn a_direct_reply_is_only_offered_to_its_own_server() {
    let again = crate::files::test_http::Http::attested("ux-switch-fixture", &[]);
    let again = again.backend.clone();
    reattaching(
        Server::Another,
        |rt, _| {
            direct(rt);
            rt.frame(1.0 / 60.0);
            type_text(rt, "ab");
        },
        |rt| {
            let poll = |rt: &mut Runtime<State>| {
                rt.update_if(|s, tx| crate::poll(s, 1.0, tx));
                rt.frame(1.0 / 60.0);
            };
            let reply = rune_theme_codenomad::shell::direct::REPLY_INPUT_KEY;
            poll(rt);
            assert!(rt.find(reply).is_none(), "the former server stays usable");
            assert_eq!(direct_reply(&rt.state), "");
            // Another server answered on the former connection.
            let launcher = rt.state.screen.launcher_mut().unwrap();
            launcher.authentication_required = false;
            poll(rt);
            let kept = rt.state.shell.direct.kept_reply("dth_a");
            assert_eq!(kept, None, "offered to an untrusted connection");
            // Its own server again, as its identity says.
            let launcher = rt.state.screen.launcher_mut().unwrap();
            launcher.connection = Some(again);
            poll(rt);
            let kept = rt.state.shell.direct.kept_reply("dth_a");
            assert_eq!(kept, Some("ab"), "the reply was lost");
        },
    );
}

#[test]
fn the_model_picker_stays_open() {
    survives_both(model_picker, model_query);
}

#[test]
fn the_agent_picker_stays_open() {
    survives_both(agent_picker, agent_query);
}

fn survives_both(focus: fn(&mut Runtime<State>), read: fn(&State) -> String) {
    for server in [Server::Replaced, Server::Same] {
        survives(server, focus, read);
    }
}

#[test]
fn the_message_field_keeps_the_keyboard() {
    survives_both(composer, draft);
}

#[test]
fn the_session_search_stays_as_typed() {
    survives_both(session_search, sessions_query);
}

#[test]
fn the_command_palette_stays_open() {
    survives_both(palette, palette_query);
}

#[test]
fn the_history_search_stays_open() {
    survives_both(history_search, history_query);
}

#[test]
fn the_file_search_stays_as_typed() {
    survives_both(file_search, file_query);
}

#[test]
fn the_answer_to_a_question_keeps_the_keyboard() {
    survives_both(answer, answer_text);
}

#[test]
fn a_direct_reply_stays_as_typed() {
    survives_both(direct, direct_reply);
}
/// Sends as the server dies: the text comes back, and the keyboard with it.
fn send_as_the_server_dies(server: Server) {
    reattaching(
        server,
        |rt, gates| {
            composer(rt);
            rt.frame(1.0 / 60.0);
            type_text(rt, "ab");
            gates.dead.store(true, Ordering::SeqCst);
            rt.key(Key::Enter.into());
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.draft.text, "", "not sent");
        },
        |rt| {
            assert_eq!(rt.state.draft.text, "ab", "the text did not come back");
            type_text(rt, "X");
            assert_eq!(rt.state.draft.text, "abX", "the keyboard did not come back");
        },
    );
}

#[test]
fn a_send_a_replaced_server_never_took_gives_the_field_back() {
    send_as_the_server_dies(Server::Replaced);
}

#[test]
fn a_click_on_the_conversation_keeps_the_keyboard_there_when_a_send_fails() {
    reattaching(
        Server::Replaced,
        |rt, gates| {
            composer(rt);
            rt.frame(1.0 / 60.0);
            type_text(rt, "ab");
            gates.dead.store(true, Ordering::SeqCst);
            rt.key(Key::Enter.into());
            rt.frame(1.0 / 60.0);
            click(rt, "history");
        },
        |rt| {
            assert_eq!(rt.state.draft.text, "ab", "the text did not come back");
            assert!(!rt.state.draft.focused, "the keyboard came back");
        },
    );
}

#[test]
fn another_server_takes_nothing_of_the_former_over() {
    reattaching(
        Server::Another,
        |rt, _| {
            palette(rt);
            rt.frame(1.0 / 60.0);
            type_text(rt, "ab");
        },
        |rt| {
            assert!(rt.state.screen.is_launcher());
            assert_eq!(palette_query(&rt.state), "");
        },
    );
}

#[test]
fn a_conversation_deleted_meanwhile_leaves_its_field_and_question_behind() {
    reattaching(
        Server::Replaced,
        |rt, gates| {
            composer(rt);
            rt.frame(1.0 / 60.0);
            type_text(rt, "ab");
            gates.deleted.lock().unwrap().insert("ses-warm".into());
        },
        |rt| {
            // Its draft is recovered for a new conversation, never handed to another one.
            assert_eq!(crate::workspace::active_session(&rt.state), None);

            assert!(rt.find("field-note").is_none(), "its question stayed");
        },
    );
}

#[test]
fn a_question_settled_meanwhile_does_not_stay_on_screen() {
    reattaching(
        Server::Replaced,
        |rt, gates| {
            answer(rt);
            type_text(rt, "ab");
            gates.question.store(false, Ordering::SeqCst);
        },
        |rt| assert!(rt.find("field-note").is_none(), "a stale question stayed"),
    );
}

/// The reason for denying is a field like any other.
#[test]
fn the_reason_for_denying_keeps_the_keyboard() {
    for server in [Server::Replaced, Server::Same] {
        survives_asked(server, |gates| &gates.permission, reason, reason_text);
    }
}

#[test]
fn a_project_closed_meanwhile_takes_the_palette_with_it() {
    reattaching(
        Server::Closed,
        |rt, _| {
            palette(rt);
            rt.frame(1.0 / 60.0);
            type_text(rt, "ab");
        },
        |rt| assert_eq!(palette_query(&rt.state), ""),
    );
}

/// Reattaches under a reader who is `reading` somewhere above the end.
fn keeps_the_place(server: Server, older_page: bool) {
    crate::platform::block_on(async {
        let gates = Gates::default();
        gates.paged.store(older_page, Ordering::SeqCst);
        let mut local = on_local_server(gates.clone()).await;
        let (rt, start) = (&mut local.rt, local.start);
        if older_page {
            open_result(rt, start, &local.backend).await;
            assert!(rt.state.history_detached, "not on an older page");
        } else {
            run(rt, start, 200, 180.0).await;
            run(rt, start, 800, 0.0).await;
        }
        let saved = place(rt);
        reattach(&mut local, &gates, server, |_| {}).await;
        run(&mut local.rt, local.start, 1_500, 0.0).await;
        assert_same_place(&local.rt, &saved);
    });
}

#[test]
fn a_reader_stays_where_they_read() {
    for server in [Server::Replaced, Server::Same] {
        keeps_the_place(server, false);
    }
}

#[test]
fn a_reader_of_an_older_page_stays_there() {
    for server in [Server::Replaced, Server::Same] {
        keeps_the_place(server, true);
    }
}

/// An open file follows its conversation to the same trusted server only.
#[test]
fn an_untrusted_connection_takes_no_open_file_over() {
    use crate::files::test_http::Http;
    let former = Http::attested("installation", &[]);
    let trusted = Http::attested("installation", &[]);
    let untrusted = Http::attested("installation", &[]);
    crate::platform::block_on(async {
        untrusted.mismatch().await;
        for (next, takes_over) in [(&trusted, true), (&untrusted, false)] {
            let (mut state, initial) = ux_state(&former.backend);
            state.screen.launcher_mut().unwrap().server_id = Some("installation".into());
            state.renew_scope();
            state.files.as_mut().unwrap().open("notes.txt".into());
            let next = Backend {
                base: next.backend.base.clone(),
                client: next.backend.client.clone(),
                client_id: next.backend.client_id.clone(),
                ..initial
            };
            crate::files::bind(&mut state, &next);
            let files = state.files.as_ref().unwrap();
            assert_eq!(files.reader.target().is_some(), takes_over);
        }
    });
}

/// Confirmed while the server is away, it says so and sends nothing; confirmed again, it goes once.
#[test]
fn a_rename_or_delete_dialog_survives_a_reattachment() {
    use crate::shell::session_actions::{open_rename, request_delete};
    use rune_theme_codenomad::shell::dialogs::DELETE_CONFIRM;
    for (server, folder) in [
        (Server::Replaced, Some("reopened")),
        (Server::Same, Some("owned")),
        (Server::Another, None),
    ] {
        for rename in [true, false] {
            crate::platform::block_on(async {
                let gates = Gates::default();
                let mut local = on_local_server(gates.clone()).await;
                local.rt.update(|s, tx| {
                    let (id, title) = ("ses-cold".to_owned(), "Title".to_owned());
                    match rename {
                        true => open_rename(s, id, title, None, tx),
                        false => request_delete(s, id, title, None, tx),
                    }
                });
                local.rt.frame(1.0 / 60.0);
                let (method, key, error) = match rename {
                    true => ("PATCH", "session-rename-input", "sessionList.rename.error"),
                    false => ("DELETE", DELETE_CONFIRM, "sessionList.delete.error"),
                };
                if rename {
                    type_text(&mut local.rt, "New");
                }
                let confirm = |rt: &mut Runtime<State>| match rename {
                    true => {
                        rt.key(Key::Enter.into());
                        rt.frame(1.0 / 60.0);
                    }
                    false => click(rt, DELETE_CONFIRM),
                };
                let says = |rt: &mut Runtime<State>| {
                    let error = Some(crate::strings::t(error));
                    rt.elements().iter().any(|e| e.text.as_deref() == error)
                };
                reattach(&mut local, &gates, server, |rt| {
                    assert!(rt.find(key).is_some(), "the dialog closed with the server");
                    confirm(rt);
                    assert!(says(rt), "nothing says it did not go");
                })
                .await;
                let Some(folder) = folder else {
                    assert!(local.rt.find(key).is_none(), "another server keeps it");
                    return;
                };
                assert!(gates.changes.lock().unwrap().is_empty(), "sent unasked");
                confirm(&mut local.rt);
                let deadline = Instant::now() + SETTLE_DEADLINE;
                while local.rt.find(key).is_some() || gates.changes.lock().unwrap().is_empty() {
                    assert!(Instant::now() < deadline, "not sent");
                    frame(&mut local.rt, local.start).await;
                }
                for _ in 0..10 {
                    frame(&mut local.rt, local.start).await;
                }
                let sent = gates.changes.lock().unwrap().clone();
                let to = format!("{method} /workspaces/{folder}/instance/api/session/ses-cold ");
                assert!(sent.len() == 1 && sent[0].starts_with(&to), "{sent:?}");
            });
        }
    }
}

/// The connection left behind is dead: a confirmation says so and nothing leaves.
#[test]
fn a_dialog_sends_nothing_once_the_server_stays_away() {
    use crate::shell::session_actions::{open_rename, request_delete};
    use rune_theme_codenomad::shell::dialogs::DELETE_CONFIRM;
    for rename in [true, false] {
        crate::platform::block_on(async {
            let gates = Gates::default();
            let mut local = on_local_server(gates.clone()).await;
            local.rt.update(|s, tx| {
                let (id, title) = ("ses-cold".to_owned(), "Title".to_owned());
                match rename {
                    true => open_rename(s, id, title, None, tx),
                    false => request_delete(s, id, title, None, tx),
                }
            });
            local.rt.frame(1.0 / 60.0);
            gates.gone.store(true, Ordering::SeqCst);
            (local.change)(true);
            let deadline = Instant::now() + SETTLE_DEADLINE;
            while !(local.rt.state.screen.launcher()).is_some_and(|l| l.server_gone()) {
                assert!(Instant::now() < deadline, "the renewal did not give up");
                frame(&mut local.rt, local.start).await;
            }
            let (key, error) = match rename {
                true => ("session-rename-input", "sessionList.rename.error"),
                false => (DELETE_CONFIRM, "sessionList.delete.error"),
            };
            assert!(local.rt.find(key).is_some(), "the dialog closed");
            match rename {
                true => local.rt.key(Key::Enter.into()),
                false => click(&mut local.rt, DELETE_CONFIRM),
            };
            for _ in 0..20 {
                frame(&mut local.rt, local.start).await;
            }
            let error = Some(crate::strings::t(error));
            let shown = local.rt.elements();
            assert!(shown.iter().any(|e| e.text.as_deref() == error), "no error");
            assert!(local.rt.find(key).is_some(), "the dialog closed");
            assert!(gates.changes.lock().unwrap().is_empty(), "sent to it");
        });
    }
}

/// The server dies and a process answers again, without waiting for the window to settle.
pub(super) async fn restart(local: &mut Local, gates: &Gates, replaced: bool) {
    gates.restarted.store(replaced, Ordering::SeqCst);
    gates.down.store(true, Ordering::SeqCst);
    local.frames.send(serde_json::json!({})).await.unwrap();
    if replaced && let Some((server, frames)) = local.next_server.take() {
        (local._server, local.frames) = (server, frames);
    }
    (local.change)(replaced);
    for _ in 0..20 {
        frame(&mut local.rt, local.start).await;
    }
    gates.down.store(false, Ordering::SeqCst);
}

/// A new process gives each folder a new ID, and the window learns it after the connection.
#[test]
fn a_confirmation_waits_for_the_reopened_folder_and_goes_there_once() {
    use crate::shell::session_actions::open_rename;
    crate::platform::block_on(async {
        let gates = Gates::default();
        let mut local = on_local_server(gates.clone()).await;
        local.rt.update(|s, tx| {
            open_rename(s, "ses-cold".into(), "Title".into(), None, tx);
        });
        local.rt.frame(1.0 / 60.0);
        type_text(&mut local.rt, "New");
        let (release, held) = codenomad_client::bounded(1);
        *gates.opening.lock().unwrap() = Some(held);
        restart(&mut local, &gates, true).await;
        let key = "session-rename-input";
        for _ in 0..100 {
            local.rt.key(Key::Enter.into());
            frame(&mut local.rt, local.start).await;
        }
        let launcher = local.rt.state.screen.launcher().unwrap();
        assert!(!launcher.signed_out(), "not reattached");
        let connection = launcher.connection.as_ref().unwrap();
        assert!(!connection.client.same_connection(&local.backend.client));
        assert!(gates.changes.lock().unwrap().is_empty(), "sent too early");
        assert!(local.rt.find(key).is_some(), "the dialog closed");
        drop(release);
        let deadline = Instant::now() + SETTLE_DEADLINE;
        while local.rt.find(key).is_some() {
            assert!(Instant::now() < deadline, "never ready");
            local.rt.key(Key::Enter.into());
            frame(&mut local.rt, local.start).await;
        }
        for _ in 0..30 {
            frame(&mut local.rt, local.start).await;
        }
        let sent = gates.changes.lock().unwrap().clone();
        let to = "PATCH /workspaces/reopened/instance/api/session/ses-cold ";
        assert!(sent.len() == 1 && sent[0].starts_with(to), "{sent:?}");
    });
}

/// After a reattachment the search is read again, and may not list every chosen conversation.
#[test]
fn a_bulk_deletion_is_never_dropped_by_a_reattachment() {
    use crate::shell::session_actions::request_bulk_delete;
    use rune_theme_codenomad::shell::dialogs::DELETE_CONFIRM;
    let confirmed = |s: &State| {
        let launcher = s.screen.launcher().unwrap();
        crate::launcher::search::Search::confirmed(s, launcher)
    };
    for still_listed in [vec!["ses-cold", "ses-rich"], vec!["ses-cold"]] {
        crate::platform::block_on(async {
            let all = still_listed.len() == 2;
            let gates = Gates::default();
            *gates.listed.lock().unwrap() = vec!["ses-cold", "ses-rich"];
            let mut local = on_local_server(gates.clone()).await;
            session_search(&mut local.rt);
            type_text(&mut local.rt, "ses-");
            let deadline = Instant::now() + SETTLE_DEADLINE;
            while !confirmed(&local.rt.state) {
                assert!(Instant::now() < deadline, "no search result");
                frame(&mut local.rt, local.start).await;
            }
            local.rt.update(|s, tx| {
                let ids = vec!["ses-cold".to_owned(), "ses-rich".to_owned()];
                request_bulk_delete(s, ids, None, tx);
            });
            local.rt.frame(1.0 / 60.0);
            *gates.listed.lock().unwrap() = still_listed;
            restart(&mut local, &gates, false).await;
            let again = |s: &State| {
                let launcher = s.screen.launcher().unwrap();
                let now = launcher.connection.as_ref().unwrap();
                !now.client.same_connection(&local.backend.client) && confirmed(s)
            };
            let deadline = Instant::now() + SETTLE_DEADLINE;
            while !again(&local.rt.state) {
                assert!(Instant::now() < deadline, "not read again");
                frame(&mut local.rt, local.start).await;
            }
            click(&mut local.rt, DELETE_CONFIRM);
            for _ in 0..30 {
                frame(&mut local.rt, local.start).await;
            }
            let mut sent = gates.changes.lock().unwrap().clone();
            sent.sort();
            assert_eq!(local.rt.find(DELETE_CONFIRM).is_some(), !all, "{sent:?}");
            assert_eq!(sent.len(), if all { 2 } else { 0 }, "{sent:?}");
            let to = |id| format!("DELETE /workspaces/owned/instance/api/session/{id}");
            for (request, id) in sent.iter().zip(["ses-cold", "ses-rich"]) {
                assert!(request.starts_with(&to(id)), "{sent:?}");
            }
        });
    }
}

/// A local server that is stopping may refuse the sign-in before the window knows it is gone.
#[test]
fn a_refused_rename_keeps_the_name_typed() {
    use crate::shell::session_actions::open_rename;
    crate::platform::block_on(async {
        let gates = Gates::default();
        let mut local = on_local_server(gates.clone()).await;
        local.rt.update(|s, tx| {
            open_rename(s, "ses-cold".into(), "Title".into(), None, tx);
        });
        local.rt.frame(1.0 / 60.0);
        type_text(&mut local.rt, "New");
        gates.refusing.store(true, Ordering::SeqCst);
        local.rt.key(Key::Enter.into());
        let says = |rt: &mut Runtime<State>| {
            let error = Some(crate::strings::t("sessionList.rename.error"));
            rt.elements().iter().any(|e| e.text.as_deref() == error)
        };
        let deadline = Instant::now() + SETTLE_DEADLINE;
        while !says(&mut local.rt) {
            assert!(Instant::now() < deadline, "the dialog or its error is gone");
            frame(&mut local.rt, local.start).await;
        }
        assert!(local.rt.find("session-rename-input").is_some());
    });
}
