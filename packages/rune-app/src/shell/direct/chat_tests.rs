//! The thread as a chat: Markdown, copy, links, and the multi-line prompt.
use super::forms_tests::question;
use super::tests::{agent_msg, desktop_runtime, make_thread};
use super::*;
use codenomad_client::direct::{FormStatus, MessageKind};
use rune::{Key, KeyEvent, Mods, Runtime, TextEdit};

const TID: &str = "dth_chat";
const SOURCE: &str = "**Bold** and [link](https://example.org)\n\n```sh\nls\n```";

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn opened(thread: DirectThread) -> Runtime<State> {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let id = thread.id.clone();
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        open_inbox(s, tx);
        open_thread(s, id, tx);
    });
    settle(&mut rt);
    rt
}

fn thread_with_one_message() -> Runtime<State> {
    let message = agent_msg(TID, "dmsg_md", MessageKind::Update, SOURCE, vec![], None);
    opened(make_thread(TID, "Chat", 0, vec![message]))
}

fn copied(rt: &mut Runtime<State>, message: &str) -> Option<String> {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.click(&format!("direct-copy-{message}"));
    settle(rt);
    clipboard.text().map(|text| text.to_string())
}

fn enter(rt: &mut Runtime<State>, shift: bool) {
    let event = KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift,
            ..Mods::default()
        },
    };
    rt.key(event.clone());
    settle(rt);
    rt.key_up(event);
}

#[test]
fn a_message_draws_its_markdown_and_copies_its_source() {
    let mut rt = thread_with_one_message();
    let drawn: Vec<String> = rt
        .elements()
        .iter()
        .filter(|el| el.path.contains("direct-msg-dmsg_md"))
        .filter_map(|el| el.text.clone())
        .collect();
    assert!(drawn.iter().any(|text| text.contains("Bold and link")));
    assert!(!drawn.iter().any(|text| text.contains("**")));
    assert!(rt.find("direct-code-dmsg_md-0-copy").is_some());
    assert_eq!(copied(&mut rt, "dmsg_md").as_deref(), Some(SOURCE));
}

#[test]
fn an_answered_question_copies_the_answers_it_shows() {
    let answer = serde_json::json!({ "q1": "pg", "q2": ["web"] });
    let mut rt = opened(question(FormStatus::Answered, Some(answer)));
    assert_eq!(
        copied(&mut rt, "dmsg_form").as_deref(),
        Some("Which database?\n• Postgres\nWhich targets?\n• Web")
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn direct_without_a_thread_target_opens_web_links_and_no_file_of_the_main_window() {
    use crate::files::test_http::Http;
    use rune::Env;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut bound = http.backend.clone();
        bound.session_directory = Some("/linked/work".into());
        // A main window whose transcript would open the file.
        let mut s = crate::init();
        s.shell.direct.opened = true;
        s.phase = crate::Phase::Ready;
        s.files = Some(http.ui(Default::default(), "test"));
        crate::git::connected_placed(&mut s, &bound, "linked");
        let body = |s: &State, _: &mut rune::Cx<State>| {
            let source = "[web](https://example.org/docs) · [file](docs/notes.txt)";
            super::card::prose(s, "dmsg_links", source)
        };
        let mut rt = Runtime::new(s, body, (600.0, 200.0), Env::new(false, 1.0));
        rt.frame(0.0);
        for href in ["docs/notes.txt", "https://example.org/docs"] {
            let [x, y, w, h] = rt
                .elements()
                .into_iter()
                .find(|node| node.role == "link" && node.key.as_deref() == Some(href))
                .unwrap_or_else(|| panic!("missing link {href}"))
                .rect;
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            rt.frame(0.02);
        }
        assert_eq!(rt.take_url_requests(), ["https://example.org/docs"]);
        assert!(rt.state.files.as_ref().unwrap().reader.target().is_none());
    });
}

#[test]
fn shift_enter_breaks_the_line_and_enter_sends_both() {
    let mut rt = thread_with_one_message();
    rt.update(|s, tx| {
        let mut draft = TextEdit::new("");
        draft.insert("a");
        s.shell.direct.drafts.insert(TID.into(), draft);
        tx.focus(theme::REPLY_INPUT_KEY, false);
    });
    settle(&mut rt);

    enter(&mut rt, true);
    assert_eq!(rt.state.shell.direct.drafts[TID].text, "a\n");
    assert!(rt.state.shell.direct.test_reply_requests.is_empty());

    rt.update(|s, _| s.shell.direct.active_draft_mut().insert("b"));
    settle(&mut rt);
    enter(&mut rt, false);
    assert_eq!(rt.state.shell.direct.test_reply_requests[0].1.text, "a\nb");
}

#[test]
fn a_choice_made_with_the_keyboard_leaves_it_in_the_reply() {
    let choice = codenomad_client::direct::Choice {
        id: "yes".into(),
        label: "Yes".into(),
    };
    let question = agent_msg(
        TID,
        "dmsg_q",
        MessageKind::Question,
        "Go?",
        vec![choice],
        None,
    );
    let mut rt = opened(make_thread(TID, "Chat", 0, vec![question]));
    rt.update(|_, tx| tx.focus("direct-choice-dmsg_q-yes", true));
    settle(&mut rt);
    enter(&mut rt, false);
    assert_eq!(rt.state.shell.direct.test_reply_requests.len(), 1);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some(theme::REPLY_INPUT_KEY)));
}
