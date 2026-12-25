//! Sending from an older page: the first Enter shows the latest messages and keeps what was typed.
use super::super::bounded;
use super::reconnect::{frame, opened};
use super::{SETTLE_DEADLINE, numbered_messages, session_record, ux_state};
use crate::{State, backend::Backend, composer::draft::Attachment, files::test_http::Http};
use codenomad_client::{Receiver, Sender};
use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Clone, Default)]
struct Server {
    /// The routes posted to.
    posts: Arc<Mutex<Vec<String>>>,
    /// Holds the next reads of the latest messages.
    slow: Arc<Mutex<Option<Receiver<()>>>>,
}

impl Server {
    async fn window(&self, session: &str, kind: &str) -> Value {
        if kind != "oldest" {
            let gate = self.slow.lock().unwrap().clone();
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
        }
        let rows = numbered_messages(session, 20);
        let (start, end) = match kind {
            "oldest" => (0, 8),
            _ => (rows.len() - 8, rows.len()),
        };
        let older = (start > 0).then(|| json!({"kind": "before", "messageID": rows[start]["id"]}));
        let newer =
            (end < rows.len()).then(|| json!({"kind": "after", "messageID": rows[end - 1]["id"]}));
        json!({"status": "window", "messages": rows[start..end], "older": older,
            "latest": newer.is_none(), "newer": newer, "userFiles": "reference-v1"})
    }

    fn posted(&self) -> Vec<String> {
        self.posts.lock().unwrap().clone()
    }
}

async fn serve(server: Server) -> (Backend, Receiver<()>) {
    let http = Http::new().await;
    let backend = http.backend.clone();
    let (hold, live) = bounded(1);
    crate::platform::spawn(async move {
        while let Some(socket) =
            codenomad_client::runtime::until_closed(&hold, http.accept_socket()).await
        {
            let (hold, server) = (hold.clone(), server.clone());
            crate::platform::spawn(async move {
                let Some(mut request) = Http::read_until_closed(socket, &hold).await else {
                    return;
                };
                let line = request.header.lines().next().unwrap();
                let target = line.split_whitespace().nth(1).unwrap();
                let path = target.split('?').next().unwrap().to_owned();
                if path == "/api/events" {
                    request
                        .send_open(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"owned\",\"status\":\"connected\"}\n\n",
                        )
                        .await;
                    hold.closed().await;
                    return;
                }
                let session = path
                    .rsplit_once("/api/session/")
                    .map(|(_, rest)| rest.split('/').next().unwrap().to_owned());
                let route = path.rsplit('/').next().unwrap().to_owned();
                let mut stamp = String::new();
                let value = if path.ends_with("/session-history/window") {
                    let id = request.body["sessionID"].as_str().unwrap().to_owned();
                    let kind = request.body["target"]["kind"].as_str().unwrap().to_owned();
                    let Some(window) =
                        codenomad_client::runtime::until_closed(&hold, server.window(&id, &kind))
                            .await
                    else {
                        return;
                    };
                    if request
                        .header
                        .to_ascii_lowercase()
                        .contains("x-codenomad-history-placement: 1")
                    {
                        let record = session_record(&id);
                        let scope = json!([
                            record["id"],
                            record["projectID"],
                            record["location"]["directory"],
                            record["revert"]
                        ]);
                        let digest = codenomad_client::speech::sha256_bytes_hex(
                            scope.to_string().as_bytes(),
                        );
                        stamp = format!("X-CodeNomad-History-Placement: {digest}\r\n");
                    }
                    window
                } else if path.ends_with("/session-history/outline") {
                    json!({"status": "outline", "rows": []})
                } else if let Some(session) = session.clone().filter(|_| {
                    matches!(
                        &*route,
                        "prompt" | "shell" | "command" | "compact" | "stage"
                    )
                }) {
                    let id = request.body["id"].clone();
                    let message = request.body["messageID"].clone();
                    server.posts.lock().unwrap().push(route);
                    json!({"data": {"id": id, "sessionID": session, "messageID": message}})
                } else if path.ends_with("/instance/api/command") {
                    json!({"location": session_record("ses-a")["location"],
                        "data": [{"name": "deploy"}]})
                } else if path == "/api/meta" {
                    json!({"apiContract": 1, "serverId": "older-send",
                        "capabilities": ["history-prefetch", "conversation-permissions"]})
                } else if path.ends_with("/instance/api/session") {
                    json!({"data": [session_record("ses-a")], "cursor": {}})
                } else if let Some(session) = session.filter(|id| *id == route) {
                    json!({"data": session_record(&session)})
                } else if path.ends_with("/message") {
                    json!({"data": [], "cursor": {}})
                } else if path == "/api/panel-scripts" {
                    json!([])
                } else if path.ends_with("/api/status") {
                    json!({"data": {}})
                } else {
                    json!({"data": []})
                };
                let body = value.to_string();
                request
                    .send(
                        &format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{stamp}Content-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        ),
                        body.as_bytes(),
                    )
                    .await;
            });
        }
    });
    (backend, live)
}

struct Older {
    rt: Runtime<State>,
    start: Instant,
    server: Server,
    _live: Receiver<()>,
}

/// `ses-a` open, on its first page.
async fn older() -> Older {
    let server = Server::default();
    let (backend, live) = serve(server.clone()).await;
    backend.attest_server().await.unwrap();
    let (mut state, initial) = ux_state(&backend);
    crate::git::connected_placed(&mut state, &initial, "root");
    crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
    let rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
    let mut older = Older {
        rt,
        start: Instant::now(),
        server,
        _live: live,
    };
    older
        .until("not opened", |s| {
            s.reader.as_ref().is_some_and(|r| r.has_visible_window()) && !s.messages.is_empty()
        })
        .await;
    assert!(opened(&older.rt, "ses-a"));
    older
        .rt
        .update(|s, tx| assert!(crate::chat::reader::oldest(s, tx)));
    older
        .until("no first page", |s| {
            s.history_detached && s.messages.first().is_some_and(|row| row.id == "ses-a-00")
        })
        .await;
    older.run().await;
    older
}

impl Older {
    async fn until(&mut self, why: &str, ready: impl Fn(&State) -> bool) {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        while !ready(&self.rt.state) {
            assert!(
                Instant::now() < deadline,
                "{why}: {:?}",
                self.server.posted()
            );
            frame(&mut self.rt, self.start).await;
        }
    }

    async fn run(&mut self) {
        for _ in 0..30 {
            frame(&mut self.rt, self.start).await;
        }
    }

    fn focused(&mut self) -> Option<String> {
        let mut key = None;
        self.rt
            .update(|_, tx| key = tx.focused().map(str::to_owned));
        key
    }

    fn click_send(&mut self) {
        let (x, y) = self.rt.find("send").expect("send button");
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
    }

    fn press_enter(&mut self) {
        let event = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        self.rt.key(event.clone());
        self.rt.key_up(event);
    }

    /// The text, attachments and focus are as typed, and nothing was posted.
    fn kept(&mut self, text: &str, attachments: usize, when: &str) {
        assert_eq!(self.rt.state.draft.text, text, "{when}");
        assert_eq!(
            self.rt.state.composer.draft.attachments.len(),
            attachments,
            "{when}"
        );
        assert_eq!(self.focused().as_deref(), Some("input"), "{when}");
        assert!(crate::composer::can_send(&self.rt.state), "button, {when}");
        assert!(self.server.posted().is_empty(), "{when}");
    }
}

#[test]
fn the_first_enter_on_an_older_page_only_shows_the_end_and_the_next_one_sends() {
    for (text, shell, attached, route) in [
        ("look at @notes.txt", false, true, "prompt"),
        ("ls", true, false, "shell"),
        ("/deploy @notes.txt", false, true, "command"),
        ("/undo", false, false, "stage"),
    ] {
        crate::platform::block_on(async {
            let mut older = older().await;
            older
                .until("no commands", |s| s.composer.picker.commands_settled())
                .await;
            if attached {
                let draft = &mut older.rt.state.composer.draft;
                draft.attachments.push(Attachment::Path("notes.txt".into()));
            }
            older.rt.state.composer.shell_mode = shell;
            older.rt.state.draft = TextEdit::new(text);
            older.rt.update(|_, tx| tx.focus("input", true));
            older.run().await;
            let count = usize::from(attached);
            let (release, gate) = bounded::<()>(1);
            *older.server.slow.lock().unwrap() = Some(gate);

            older.click_send();
            older.kept(text, count, route);
            older.run().await;
            older.kept(text, count, "the end still being read");
            // The alternate send, while the end is read.
            older.rt.update(|s, tx| crate::composer::send(s, tx, true));
            older.run().await;
            older.kept(text, count, "a second time during the read");

            drop(release);
            older
                .until("not at the end", |s| {
                    !s.history_detached && s.messages.iter().any(|row| row.id == "ses-a-19")
                })
                .await;
            older.run().await;
            assert_eq!(older.rt.scroll_at_bottom("history"), Some(true), "{route}");
            older.kept(text, count, "at the end");

            older.press_enter();
            older.until(route, |s| s.draft.text.is_empty()).await;
            older
                .until(route, |s| !s.composer.pending() || route == "stage")
                .await;
            older.run().await;
            assert_eq!(older.server.posted(), [route]);
        });
    }
}
