//! A reply's files are never lost, sent twice or moved to another thread.
use super::tests::{agent_msg, desktop_runtime, make_thread};
use super::*;
use crate::platform::device_picker::{Offer, document_offer};
use codenomad_client::direct::{DeliveryState, MessageFile, MessageKind};
use rune::Runtime;

const A: &str = "dth_files_a";
const B: &str = "dth_files_b";

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn two_threads() -> Runtime<State> {
    let mut rt = desktop_runtime((1100.0, 800.0));
    rt.update(|s, tx| {
        for id in [A, B] {
            let message = agent_msg(id, "dmsg_1", MessageKind::Update, "Ready", vec![], None);
            s.shell
                .direct
                .apply_thread(make_thread(id, id, 0, vec![message]));
        }
        open_inbox(s, tx);
        open_thread(s, A.into(), tx);
    });
    settle(&mut rt);
    rt
}

fn offer(name: &str) -> Offer {
    // An image is held only with a header the decoder accepts.
    let bytes: &[u8] = if name.ends_with(".png") {
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01"
    } else {
        b"a"
    };
    document_offer(rune::file_dialog::FileHandle::from_bytes(name, bytes))
}

/// Attaches `name` to `thread`, then runs `meanwhile` before the file has been read.
fn attach(rt: &mut Runtime<State>, thread: &str, name: &str, meanwhile: impl FnOnce(&mut State)) {
    let (wake, ready) = std::sync::mpsc::channel();
    rt.update(|s, _| {
        s.wake = std::sync::Arc::new(move || {
            let _ = wake.send(());
        });
        files::add(s, thread, [offer(name)]);
        meanwhile(s);
    });
    while rt.state.shell.direct.files.is_reading(thread) {
        ready
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        rt.update(|s, _| {
            files::poll(s);
        });
    }
    settle(rt);
}

fn names(rt: &Runtime<State>, thread: &str) -> Vec<String> {
    rt.state
        .shell
        .direct
        .files
        .field(thread)
        .iter()
        .filter_map(files::prompt_file)
        .filter_map(|file| file.name)
        .collect()
}

fn submit(rt: &mut Runtime<State>) {
    rt.update(submit_draft_reply);
    settle(rt);
}

fn request(rt: &Runtime<State>, index: usize) -> (&str, &ReplyRequest) {
    let (thread, request) = &rt.state.shell.direct.test_reply_requests[index];
    (thread, request)
}

/// Answers the reply of `A` on its way.
fn answer(rt: &mut Runtime<State>, result: Result<ReplyResponse, Error>) {
    let (out, rx) = bounded(1);
    out.try_send(result).unwrap();
    rt.update(|s, tx| {
        s.shell.direct.send_in_flight.get_mut(A).unwrap().rx = rx;
        poll(s, tx);
    });
    settle(rt);
}

/// The server's record of `request`.
fn recorded(request: &ReplyRequest, status: DeliveryStatus) -> ReplyResponse {
    let mut message = agent_msg(A, "dmsg_u", MessageKind::Reply, &request.text, vec![], None);
    message.sender = Sender::User;
    message.client_message_id = Some(request.client_message_id.clone());
    message.files = request
        .files
        .iter()
        .map(|file| MessageFile {
            name: file.name.clone().unwrap_or_default(),
            mime: "text/plain".into(),
            size: 1,
            sha256: String::new(),
        })
        .collect();
    message.delivery = Some(DeliveryState {
        status,
        opencode_message_id: "msg_u".into(),
        delivered_at: None,
        error: None,
        attempts: 1,
    });
    ReplyResponse {
        thread: make_thread(A, A, 0, vec![message.clone()]),
        message,
        deduplicated: false,
    }
}

#[test]
fn a_file_stays_with_its_thread_and_leaves_only_once_read() {
    let mut rt = two_threads();
    attach(&mut rt, A, "a.txt", |s| {
        // Not read yet: A cannot send without it, B sends without it.
        s.shell.direct.active_draft_mut().insert("for A");
        let mut tx = rune::Tx::default();
        submit_draft_reply(s, &mut tx);
        assert!(s.shell.direct.test_reply_requests.is_empty());
        open_thread(s, B.into(), &mut tx);
        s.shell.direct.active_draft_mut().insert("for B");
        submit_draft_reply(s, &mut tx);
    });
    let (thread, sent) = request(&rt, 0);
    assert_eq!((thread, sent.files.len()), (B, 0));
    assert_eq!(names(&rt, A), ["a.txt"]);
    assert!(names(&rt, B).is_empty());
}

#[test]
fn a_retry_carries_the_same_files_and_delivery_keeps_those_added_since() {
    let mut rt = two_threads();
    attach(&mut rt, A, "a.txt", |_| {});
    submit(&mut rt);
    let first = request(&rt, 0).1.clone();
    assert_eq!(first.text, "");
    assert_eq!(first.files[0].uri, "data:text/plain;base64,YQ==");

    answer(&mut rt, Err(Error::Unavailable));
    assert_eq!(names(&rt, A), ["a.txt"]);
    submit(&mut rt);
    assert_eq!(request(&rt, 1).1, &first);

    // The same file again, while the reply is on its way.
    attach(&mut rt, A, "a.txt", |_| {});
    answer(&mut rt, Ok(recorded(&first, DeliveryStatus::Delivered)));
    assert_eq!(names(&rt, A), ["a.txt"]);
    submit(&mut rt);
    let next = request(&rt, 2).1;
    assert_eq!(next.files.len(), 1);
    assert_ne!(next.client_message_id, first.client_message_id);
}

#[test]
fn a_sent_image_stays_under_its_name_after_delivery() {
    let mut rt = two_threads();
    attach(&mut rt, A, "a.png", |_| {});
    submit(&mut rt);
    let first = request(&rt, 0).1.clone();
    answer(&mut rt, Ok(recorded(&first, DeliveryStatus::Delivered)));
    // OpenCode may still queue the message: the held bytes show it.
    let direct = &rt.state.shell.direct;
    assert!(direct.files.sent(&first.client_message_id).is_empty());
    assert!(direct.images.picture("msg_u", 0, "a.png").is_some());
    assert!(direct.images.picture("msg_u", 0, "b.png").is_none());
}

#[test]
fn files_nothing_can_retry_are_not_kept() {
    let mut rt = two_threads();
    attach(&mut rt, A, "a.txt", |_| {});
    let sent = |rt: &Runtime<State>, index: usize| {
        let id = &request(rt, index).1.client_message_id;
        rt.state.shell.direct.files.sent(id).len()
    };

    // Never recorded, then something else is sent.
    submit(&mut rt);
    answer(&mut rt, Err(Error::Unavailable));
    assert_eq!(sent(&rt, 0), 1);
    rt.update(|s, _| s.shell.direct.active_draft_mut().insert("other"));
    submit(&mut rt);
    answer(&mut rt, Err(Error::Unavailable));
    assert_eq!((sent(&rt, 0), sent(&rt, 1)), (0, 1));

    submit(&mut rt);
    answer(&mut rt, Err(Error::Conflict));
    assert_eq!(sent(&rt, 2), 0);
    assert_eq!(names(&rt, A), ["a.txt"]);
}

#[test]
fn a_failed_message_is_retried_with_its_files_or_not_at_all() {
    let mut rt = two_threads();
    attach(&mut rt, A, "a.txt", |s| {
        s.shell.direct.active_draft_mut().insert("see this");
    });
    submit(&mut rt);
    let first = request(&rt, 0).1.clone();
    answer(&mut rt, Ok(recorded(&first, DeliveryStatus::Failed)));
    assert!(names(&rt, A).is_empty());

    // Copy takes the words shown, not the file names.
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.click("direct-copy-dmsg_u");
    settle(&mut rt);
    assert_eq!(
        clipboard.text().map(|t| t.to_string()).as_deref(),
        Some("see this")
    );

    rt.click("direct-retry-dmsg_u");
    settle(&mut rt);
    assert_eq!(request(&rt, 1).1.client_message_id, first.client_message_id);
    assert_eq!(request(&rt, 1).1.files, first.files);
    answer(&mut rt, Ok(recorded(&first, DeliveryStatus::Failed)));

    // As after a restart: the files are gone, so is the button.
    rt.update(|s, _| s.shell.direct.files = Default::default());
    settle(&mut rt);
    assert!(rt.find("direct-msg-dmsg_u").is_some());
    assert!(rt.find("direct-retry-dmsg_u").is_none());
}
