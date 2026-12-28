//! Back on a conversation a little above the end while its answer is written without a pause.
use super::reading_position::{
    assert_same_place, choose, on_kept_page, open, place, pump_until, run,
};
use super::undone_place::{lose_opencode, native, status};
use super::{Gates, bounded, ux_fixture};
use crate::State;
use rune::Runtime;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

const ROW: &str = "live-reply";

/// The answer of a conversation still being written, as the fixture serves it.
#[derive(Clone, Default)]
pub(super) struct Reply {
    /// Its conversation and text.
    text: Arc<Mutex<Option<(&'static str, String)>>>,
    /// Notified for each word sent.
    sent: Arc<tokio::sync::Notify>,
    stopped: Arc<AtomicBool>,
    /// Words written meanwhile never reach the client.
    muted: Arc<AtomicBool>,
    /// A window finds the answer begun and none of its text saved yet.
    unsaved: Arc<AtomicBool>,
    /// Nor does the message tail hold any of it.
    untold: Arc<AtomicBool>,
}

impl Reply {
    /// As a window of the history gives it.
    pub(super) fn row(&self, session: &str) -> Option<Value> {
        self.row_without(session, &self.unsaved)
    }

    /// As the message tail gives it.
    pub(super) fn tail_row(&self, session: &str) -> Option<Value> {
        self.row_without(session, &self.untold)
    }

    fn row_without(&self, session: &str, hidden: &AtomicBool) -> Option<Value> {
        let text = self.text.lock().unwrap();
        let (_, text) = text.as_ref().filter(|(of, _)| *of == session)?;
        let text = if hidden.load(SeqCst) { "" } else { text };
        Some(json!({
            "id": ROW,
            "type": "assistant",
            "agent": "build",
            "model": { "providerID": "fixture", "id": "fixture" },
            "time": { "created": 1_700_000_100_000u64 },
            "content": [{ "type": "text", "text": text }]
        }))
    }

    /// A window read of the conversation outlasts a few words of its answer.
    pub(super) async fn outlast_words(&self, session: &str) {
        if self.row(session).is_none() || self.stopped.load(SeqCst) {
            return;
        }
        let words = async {
            for _ in 0..3 {
                self.sent.notified().await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_millis(500), words).await;
    }

    /// A word every 40 ms, under the delays the reader waits for a quiet moment.
    pub(super) fn write(&self, session: &'static str, frames: codenomad_client::Sender<Value>) {
        // What no window holds yet is sent from its first word.
        let held = if self.unsaved.load(SeqCst) { "" } else { "w0 " };
        *self.text.lock().unwrap() = Some((session, held.into()));
        let reply = self.clone();
        crate::platform::spawn(async move {
            while !reply.stopped.load(SeqCst) {
                let (frame, muted) = {
                    let mut text = reply.text.lock().unwrap();
                    (next_word(&mut text), reply.muted.load(SeqCst))
                };
                if !muted && frames.send(frame).await.is_err() {
                    break;
                }
                reply.sent.notify_waiters();
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        });
    }

    /// The stream is heard again: the next word travels between `before` and `after`, all three in
    /// one write, and the words which follow are sent.
    fn heard_again(&self, frames: &codenomad_client::Sender<Value>, before: Value, after: Value) {
        let mut text = self.text.lock().unwrap();
        let word = next_word(&mut text);
        frames.try_send(json!([before, word, after])).unwrap();
        self.muted.store(false, SeqCst);
    }
    fn written(&self) -> Vec<String> {
        let text = self.text.lock().unwrap();
        let words = text.as_ref().unwrap().1.split_whitespace();
        words.map(str::to_owned).collect()
    }
}

/// Writes the next word of the answer and returns the frame which carries it.
fn next_word(text: &mut Option<(&'static str, String)>) -> Value {
    let (session, text) = text.as_mut().unwrap();
    let word = format!("w{} ", text.split_whitespace().count());
    text.push_str(&word);
    json!({"type": "instance.event", "instanceId": "owned",
        "event": {"type": "session.text.delta", "created": 1_700_000_100_000u64,
            "data": {"sessionID": session, "assistantMessageID": ROW,
                "ordinal": 0, "delta": word}}})
}

fn shown(s: &State) -> Vec<String> {
    let row = s.messages.iter().find(|row| row.id == ROW);
    let words = row.map_or("", |row| row.body.as_str()).split_whitespace();
    words.map(str::to_owned).collect()
}

/// The answer is on screen and follows what is written, every word once.
pub(super) async fn follows(rt: &mut Runtime<State>, start: Instant, reply: &Reply) {
    let returned = Instant::now();
    pump_until(rt, start, "the answer being written is missing", |s| {
        !shown(s).is_empty()
    })
    .await;
    assert!(
        returned.elapsed() < Duration::from_secs(3),
        "the answer being written came late"
    );
    run(rt, start, 1500, 0.0).await;
    let (screen, written) = (shown(&rt.state), reply.written());
    assert!(
        written.len() - screen.len() < 25,
        "the screen is behind: {} words of {}",
        screen.len(),
        written.len()
    );
    assert_eq!(screen, written[..screen.len()], "a word lost or twice");
    reply.stopped.store(true, SeqCst);
    let written = reply.written();
    pump_until(rt, start, "the end of the answer is missing", |s| {
        shown(s) == written
    })
    .await;
}

#[test]
fn an_answer_being_written_stays_live_on_return_above_the_end() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        gates.reply.write("ses-rich", frames.clone());
        let mut rt = open(&backend, None);
        let start = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        pump_until(&mut rt, start, "not opened", |s| !shown(s).is_empty()).await;
        run(&mut rt, start, 1000, 0.0).await;
        for _ in 0..3 {
            rt.wheel(700.0, 420.0, 40.0);
            rt.frame(1.0 / 60.0);
        }
        run(&mut rt, start, 800, 0.0).await;
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));
        let left = place(&rt);

        choose(&mut rt, start, "ses-a").await;
        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        follows(&mut rt, start, &gates.reply).await;
        assert_same_place(&rt, &left);
    });
}

#[test]
fn a_kept_older_page_whose_read_reaches_the_end_goes_live() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        gates.paged.store(true, SeqCst);
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        let release = on_kept_page(&mut rt, start, &backend, &gates).await;
        let left = place(&rt);

        // The conversation now ends within what is read around the place.
        gates.around_to_end.store(true, SeqCst);
        gates.reply.write("ses-cold", frames.clone());
        drop(release);
        follows(&mut rt, start, &gates.reply).await;
        assert!(!rt.state.history_detached, "still taken for an older page");
        assert_same_place(&rt, &left);
    });
}

/// How the client came to miss words of an answer being written.
#[derive(Clone, Copy)]
enum Missed {
    /// OpenCode was lost, and a word arrives before the read which follows its return.
    Cut,
    /// Its hello comes after that read, with words lost in between.
    LateHello,
    /// The server says frames were dropped.
    Resync,
}

/// The missed words are on screen while the answer is still written, though no window ever holds
/// them: each signal has one read, which does not wait for the stream to pause.
fn missed_words_are_read(missed: Missed) {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        run(&mut rt, start, 1000, 0.0).await;
        let (reply, muted) = (&gates.reply, &gates.reply.muted);
        // The answer is built on screen from live words alone, as one begun there.
        reply.unsaved.store(true, SeqCst);
        reply.untold.store(true, SeqCst);
        let (release, held) = bounded::<()>(1);
        *gates.window.lock().unwrap() = Some(held);
        let asked = Instant::now();
        rt.update(|s, tx| super::super::choose(s, "ses-rich".into(), tx));
        // The second request is the conversation's own: it now hears the stream.
        pump_until(&mut rt, start, "not asked", |_| {
            gates.count_after("window", asked) > 1
        })
        .await;
        reply.write("ses-rich", frames.clone());
        run(&mut rt, start, 300, 0.0).await;
        *gates.window.lock().unwrap() = None;
        drop(release);
        pump_until(&mut rt, start, "not opened", |s| !shown(s).is_empty()).await;
        reply.untold.store(false, SeqCst);
        run(&mut rt, start, 1000, 0.0).await;
        let whole = shown(&rt.state);
        assert_eq!(whole, reply.written()[..whole.len()], "before the cut");

        if !matches!(missed, Missed::Resync) {
            lose_opencode(&mut rt, start, &frames).await;
        }
        let since = Instant::now();
        muted.store(true, SeqCst);
        run(&mut rt, start, 500, 0.0).await;
        if matches!(missed, Missed::LateHello) {
            let lost = reply.written().len();
            frames.send(status("connected")).await.unwrap();
            muted.store(false, SeqCst);
            // The read leaves without the hello and makes up for the cut; words are lost again.
            pump_until(&mut rt, start, "the cut was not read", |s| {
                let screen = shown(s);
                screen.len() > lost && screen == reply.written()[..screen.len()]
            })
            .await;
            muted.store(true, SeqCst);
            let lost = reply.written().len() + 5;
            pump_until(&mut rt, start, "not written", |_| {
                reply.written().len() > lost
            })
            .await;
        }
        let before = gates.count_after("window", since);
        let hello = native("server.connected", json!({}));
        match missed {
            // The word between the two arrives before the read can leave.
            Missed::Cut => reply.heard_again(&frames, status("connected"), hello),
            Missed::LateHello => frames.send(hello).await.unwrap(),
            Missed::Resync => {
                // A text too large to relay says the same as a dropped frame.
                let data = json!({"sessionID": "ses-rich", "text": "x".repeat(300 * 1024)});
                frames
                    .send(native("session.synthetic", data))
                    .await
                    .unwrap();
            }
        }
        muted.store(false, SeqCst);
        run(&mut rt, start, 1000, 0.0).await;
        let read = gates.count_after("window", since) - before;
        follows(&mut rt, start, reply).await;
        assert_eq!(read, 1);
    });
}

#[test]
fn words_missed_in_a_cut_are_read_while_the_answer_is_written() {
    missed_words_are_read(Missed::Cut);
}

#[test]
fn words_missed_before_a_late_hello_are_read_while_the_answer_is_written() {
    missed_words_are_read(Missed::LateHello);
}

#[test]
fn words_missed_in_a_resync_are_read_while_the_answer_is_written() {
    missed_words_are_read(Missed::Resync);
}
