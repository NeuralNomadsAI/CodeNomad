//! Back on a conversation a little above the end while its answer is written without a pause.
use super::reading_position::{
    assert_same_place, choose, on_kept_page, open, place, pump_until, run,
};
use super::{Gates, ux_fixture};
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
}

impl Reply {
    pub(super) fn row(&self, session: &str) -> Option<Value> {
        let text = self.text.lock().unwrap();
        let (_, text) = text.as_ref().filter(|(of, _)| *of == session)?;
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
        *self.text.lock().unwrap() = Some((session, "w0 ".into()));
        let reply = self.clone();
        crate::platform::spawn(async move {
            for n in 1.. {
                if reply.stopped.load(SeqCst) {
                    break;
                }
                let word = format!("w{n} ");
                reply
                    .text
                    .lock()
                    .unwrap()
                    .as_mut()
                    .unwrap()
                    .1
                    .push_str(&word);
                let frame = json!({"type": "instance.event", "instanceId": "owned",
                    "event": {"type": "session.text.delta", "created": 1_700_000_100_000u64,
                        "data": {"sessionID": session, "assistantMessageID": ROW,
                            "ordinal": 0, "delta": word}}});
                if frames.send(frame).await.is_err() {
                    break;
                }
                reply.sent.notify_waiters();
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        });
    }

    fn written(&self) -> Vec<String> {
        let text = self.text.lock().unwrap();
        let words = text.as_ref().unwrap().1.split_whitespace();
        words.map(str::to_owned).collect()
    }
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
