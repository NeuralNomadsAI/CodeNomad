//! An older page on screen which no read has replaced: its read stays owed, whatever happens.
use super::live_return::follows;
use super::reading_position::{assert_same_place, on_kept_page, open, place, pump_until, run};
use super::{Backend, Gates, ux_fixture};
use crate::State;
use codenomad_client::Sender;
use rune::Runtime;
use serde_json::{Value, json};
use std::{
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};

struct Kept {
    rt: Runtime<State>,
    start: Instant,
    gates: Gates,
    frames: Sender<Value>,
    /// Dropped to let the read around the place answer.
    release: Option<Sender<()>>,
    _server: (Backend, codenomad_client::Receiver<()>),
}

/// Back on the older page of `ses-cold` kept in memory, its read held back.
async fn kept() -> Kept {
    let gates = Gates::default();
    gates.paged.store(true, SeqCst);
    let (backend, server, frames) = ux_fixture(gates.clone()).await;
    backend.attest_server().await.unwrap();
    let mut rt = open(&backend, None);
    let start = Instant::now();
    let release = on_kept_page(&mut rt, start, &backend, &gates).await;
    Kept {
        rt,
        start,
        gates,
        frames,
        release: Some(release),
        _server: (backend, server),
    }
}

impl Kept {
    async fn fail_the_read(&mut self) {
        self.release = None;
        pump_until(&mut self.rt, self.start, "the read did not fail", |s| {
            s.history_error
        })
        .await;
    }

    async fn status(&self, status: &str) {
        let frame = json!({"type": "instance.eventStatus", "instanceId": "owned",
            "status": status});
        self.frames.send(frame).await.unwrap();
    }

    /// A reply to a message sent from elsewhere starts.
    async fn starts(&self, id: &str) {
        let frame = json!({"type": "instance.event", "instanceId": "owned",
            "event": {"type": "session.step.started", "created": 1_700_000_100_000u64,
                "data": {"sessionID": "ses-cold", "assistantMessageID": id}}});
        self.frames.send(frame).await.unwrap();
    }

    /// It must not show after the older page.
    async fn gains_no_live_row(&mut self) {
        self.starts("live-hole").await;
        run(&mut self.rt, self.start, 600, 0.0).await;
        assert!(
            !self
                .rt
                .state
                .messages
                .iter()
                .any(|row| row.id == "live-hole"),
            "a live row after an older page"
        );
    }
}

#[test]
fn an_unreadable_kept_page_is_read_after_reconnecting() {
    crate::platform::block_on(async {
        let mut kept = kept().await;
        let left = place(&kept.rt);
        kept.gates.blocked.store(true, SeqCst);
        kept.fail_the_read().await;
        kept.gains_no_live_row().await;
        // As on any older page, the composer does not send from it.
        kept.rt.state.draft = rune::TextEdit::new("again");
        assert!(!crate::composer::can_send(&kept.rt.state));

        kept.status("disconnected").await;
        run(&mut kept.rt, kept.start, 300, 0.0).await;
        kept.gates.blocked.store(false, SeqCst);
        // Meanwhile a message was sent from elsewhere, and its answer is being written.
        kept.gates.around_to_end.store(true, SeqCst);
        kept.gates.reply.write("ses-cold", kept.frames.clone());
        kept.status("connected").await;

        follows(&mut kept.rt, kept.start, &kept.gates.reply).await;
        assert!(!kept.rt.state.history_detached);
        assert_same_place(&kept.rt, &left);
    });
}

#[test]
fn the_start_asked_over_an_unreadable_kept_page_gains_no_live_row() {
    crate::platform::block_on(async {
        let mut kept = kept().await;
        kept.rt
            .update(|s, tx| assert!(crate::chat::reader::oldest(s, tx)));
        kept.gates.blocked.store(true, SeqCst);
        kept.fail_the_read().await;
        kept.gains_no_live_row().await;
        // Another read asked from the page, as a change of message content does.
        kept.rt
            .update(|s, _| crate::chat::reader::refresh_for_filter_change(s));
        run(&mut kept.rt, kept.start, 600, 0.0).await;
        kept.gains_no_live_row().await;

        // Asking for the end gives the page up, and the conversation is what arrives.
        kept.rt.update(|s, tx| crate::chat::reader::latest(s, tx));
        pump_until(&mut kept.rt, kept.start, "the page stayed", |s| {
            !s.history_detached
        })
        .await;
        kept.starts("live-after").await;
        pump_until(&mut kept.rt, kept.start, "no live row", |s| {
            s.messages.iter().any(|row| row.id == "live-after")
        })
        .await;
        let reader = kept.rt.state.reader.as_ref().unwrap();
        assert!(!reader.has_gap() && !reader.is_resuming());
        kept.rt.state.draft = rune::TextEdit::new("again");
        assert!(crate::composer::can_send(&kept.rt.state));
    });
}

#[test]
fn a_kept_page_whose_read_gave_up_is_read_again_when_the_turn_ends() {
    crate::platform::block_on(async {
        let mut kept = kept().await;
        let left = place(&kept.rt);
        kept.gates.unreadable_around.store(true, SeqCst);
        kept.fail_the_read().await;
        kept.gates.unreadable_around.store(false, SeqCst);
        let frame = json!({"type": "instance.event", "instanceId": "owned",
            "event": {"type": "session.execution.succeeded", "created": 1_700_000_100_000u64,
                "data": {"sessionID": "ses-cold"}}});
        kept.frames.send(frame).await.unwrap();

        let ended = Instant::now();
        pump_until(&mut kept.rt, kept.start, "not read again", |s| {
            !s.history_error && s.reader.as_ref().unwrap().has_visible_window()
        })
        .await;
        assert!(
            ended.elapsed() < Duration::from_secs(3),
            "not at the turn's end"
        );
        run(&mut kept.rt, kept.start, 500, 0.0).await;
        assert!(kept.rt.state.history_detached);
        assert_same_place(&kept.rt, &left);
    });
}
