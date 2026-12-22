use super::super::*;
use crate::{Phase, init};
use codenomad_client::recovery::demand::Target;
use rune::{Env, Runtime};

#[test]
fn an_offline_send_points_the_waiting_resume_at_the_end() {
    let mut s = init();
    s.phase = Phase::Ready;
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (640.0, 480.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        let old = Bookmark::Message {
            id: "old".into(),
            offset: 0.0,
        };
        let reader = s.reader.as_mut().unwrap();
        reader.install(false);
        reader.resume(old);
        reader.offline_send = true;
        assert_eq!(
            lane.demand.current().target,
            Some(Target::Around("old".into()))
        );
        follow_sent(s, tx);
    });
    assert_eq!(lane.demand.current().target, Some(Target::Latest));

    // Still offline: another message can be sent, and scrolling up wins over the reconnect.
    let reader = rt.state.reader.as_ref().unwrap();
    assert!(!reader.blocks_send_while(true));
    let reading = rt.state.transcript_display.reading();
    assert!(!reader.user_scrolled_while_resuming(reading));
    reading.bump_manual_scroll();
    assert!(reader.user_scrolled_while_resuming(reading));
}
