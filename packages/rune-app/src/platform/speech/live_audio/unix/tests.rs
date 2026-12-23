use std::{
    io::Read,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::bounded;

use super::super::super::CaptureError;
use super::super::{LiveAudioEvent, pcm16_rms, send_event};
use super::stream_input;

#[test]
fn pipe_streams_complete_samples_before_unexpected_eof() {
    let mut events = Vec::new();
    stream_input(
        (&[1, 2, 3][..]).chain(&[4, 5, 6][..]),
        320,
        || false,
        |pcm, _| pcm.to_vec(),
        &AtomicBool::new(false),
        false,
        &AtomicU32::new(0),
        |event| events.push(event),
    );
    let pcm = |bytes: &[u8]| LiveAudioEvent::InputPcm {
        pcm_base64: STANDARD.encode(bytes),
        rms: pcm16_rms(bytes),
    };
    assert_eq!(
        events,
        [
            pcm(&[1, 2]),
            pcm(&[3, 4, 5, 6]),
            LiveAudioEvent::Error(CaptureError::Failed),
        ]
    );
}

#[test]
fn unexpected_eof_reaches_a_full_audio_queue() {
    let (tx, rx) = bounded(128);
    let mic_tx = tx.clone();
    stream_input(
        &[0u8; 128 * 2][..],
        2,
        || false,
        |pcm, _| pcm.to_vec(),
        &AtomicBool::new(false),
        false,
        &AtomicU32::new(0),
        |event| send_event(&mic_tx, event),
    );
    drop(mic_tx);
    assert!(tx.is_full());
    for _ in 0..127 {
        assert!(matches!(rx.try_recv(), Ok(LiveAudioEvent::InputPcm { .. })));
    }
    assert_eq!(
        rx.try_recv(),
        Ok(LiveAudioEvent::Error(CaptureError::Failed))
    );
}

#[test]
fn muted_partial_sample_stays_silent_and_stopping_is_not_an_error() {
    let muted = AtomicBool::new(true);
    let stop = AtomicBool::new(false);
    let mut chunks = Vec::new();
    stream_input(
        (&[1, 2, 3][..]).chain(&[4][..]),
        320,
        || stop.load(Ordering::Acquire),
        |pcm, _| pcm.to_vec(),
        &muted,
        true,
        &AtomicU32::new(0),
        |event| {
            let LiveAudioEvent::InputPcm { pcm_base64, .. } = event else {
                panic!("unexpected event: {event:?}");
            };
            chunks.push(STANDARD.decode(pcm_base64).unwrap());
            if !muted.swap(false, Ordering::AcqRel) {
                stop.store(true, Ordering::Release);
            }
        },
    );
    assert_eq!(chunks, [[0, 0], [0, 4]]);
}
