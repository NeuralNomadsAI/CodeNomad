//! The thread as a chat: Markdown, copy, and the multi-line prompt.
use super::tests::{agent_msg, desktop_runtime, make_thread};
use super::*;
use codenomad_client::direct::MessageKind;
use rune::{Key, KeyEvent, Mods, Runtime, TextEdit};

const TID: &str = "dth_chat";
const SOURCE: &str = "**Bold** and [link](https://example.org)\n\n```sh\nls\n```";

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn thread_with_one_message() -> Runtime<State> {
    let mut rt = desktop_runtime((1100.0, 800.0));
    let message = agent_msg(TID, "dmsg_md", MessageKind::Update, SOURCE, vec![], None);
    let thread = make_thread(TID, "Chat", 0, vec![message]);
    rt.update(|s, tx| {
        s.shell.direct.apply_thread(thread);
        open_inbox(s, tx);
        open_thread(s, TID.into(), tx);
    });
    settle(&mut rt);
    rt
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

    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.click("direct-copy-dmsg_md");
    settle(&mut rt);
    assert_eq!(
        clipboard.text().map(|text| text.to_string()).as_deref(),
        Some(SOURCE)
    );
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
