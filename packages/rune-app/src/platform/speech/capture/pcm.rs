use super::{API_PCM_RATE, CaptureError, HEX_PCM_RATE, RecordedAudio, Tail};
use crate::platform::speech::wav;

pub(super) fn capture_rate(rate: u32) -> u32 {
    if rate == API_PCM_RATE {
        API_PCM_RATE
    } else {
        HEX_PCM_RATE
    }
}

pub(super) fn byte_limit(rate: u32, requested: usize) -> usize {
    requested.min(rate as usize * 2 * wav::MAX_RECORDING_SECONDS) & !1
}

#[cfg(any(test, all(unix, not(any(target_os = "macos", mobile)))))]
pub(super) const WORKER_READY: u8 = 1;

#[cfg(any(test, all(unix, not(any(target_os = "macos", mobile)))))]
pub(super) fn worker_payload(chunk: &[u8]) -> Result<&[u8], CaptureError> {
    match chunk.split_first() {
        Some((&WORKER_READY, pcm)) => Ok(pcm),
        _ => Err(CaptureError::Failed),
    }
}

pub(super) struct Pcm {
    data: Vec<u8>,
    limit: usize,
    rate: u32,
    tail: Tail,
}

impl Pcm {
    pub(super) fn new(rate: u32, requested: usize) -> Self {
        let limit = byte_limit(rate, requested);
        Self {
            data: Vec::with_capacity(limit.min(rate as usize * 2)),
            limit,
            rate,
            tail: Tail::default(),
        }
    }

    /// Lets `tail` read the recording while it grows.
    #[cfg(all(unix, not(test)))]
    pub(super) fn tailed(mut self, tail: Tail) -> Self {
        tail.set_rate(self.rate);
        self.tail = tail;
        self
    }

    pub(super) fn push(&mut self, data: &[u8]) {
        let take = data.len().min(self.limit - self.data.len());
        self.data.extend_from_slice(&data[..take]);
        self.tail.push(&data[..take]);
    }

    pub(super) fn full(&self) -> bool {
        self.data.len() == self.limit
    }

    pub(super) fn finish(self) -> Result<RecordedAudio, CaptureError> {
        let bytes =
            wav::encode_mono_s16le_wav_at(&self.data, self.rate).ok_or(CaptureError::Empty)?;
        Ok(RecordedAudio {
            bytes,
            mime_type: "audio/wav".into(),
            filename: "prompt-input.wav".into(),
            canonical_wav: self.rate == wav::PCM_RATE,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Mode {
    Record,
    Finish,
    Cancel,
}

impl Mode {
    fn read(value: u8, shutting_down: bool) -> Self {
        match (value, shutting_down) {
            (_, true) | (2, false) => Self::Cancel,
            (1, false) => Self::Finish,
            _ => Self::Record,
        }
    }
}

#[cfg(all(unix, not(test)))]
pub(super) fn spawn(
    wake: codenomad_client::Wake,
    capture: impl FnOnce(&dyn Fn() -> Mode, &dyn Fn()) -> Result<RecordedAudio, CaptureError>
    + Send
    + 'static,
) -> Result<super::CaptureHandle, CaptureError> {
    spawn_event(wake, move |control, started, _| {
        super::CaptureEvent::Finished(capture(control, started))
    })
}

/// [`spawn`] for a worker that ends on an event of its own choosing, and may report the words
/// heard so far: `false` asks it to report them again later.
#[cfg(all(unix, not(test)))]
pub(super) fn spawn_event(
    wake: codenomad_client::Wake,
    capture: impl FnOnce(&dyn Fn() -> Mode, &dyn Fn(), &dyn Fn(String) -> bool) -> super::CaptureEvent
    + Send
    + 'static,
) -> Result<super::CaptureHandle, CaptureError> {
    use super::{CaptureEvent, CaptureHandle};
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    };

    let mode = Arc::new(AtomicU8::new(Mode::Record as u8));
    let worker_mode = mode.clone();
    let (tx, rx) = codenomad_client::bounded(2);
    std::thread::Builder::new()
        .name("rune-mic-capture".into())
        .spawn(move || {
            let control = || {
                Mode::read(
                    worker_mode.load(Ordering::Acquire),
                    crate::platform::speech::is_shutting_down(),
                )
            };
            let started = || {
                if control() == Mode::Record {
                    let _ = tx.try_send(CaptureEvent::Started);
                    wake();
                }
            };
            // Words only enter an empty channel: the ending always finds room.
            let partial = |words| {
                let sent = tx.is_empty() && tx.try_send(CaptureEvent::Partial(words)).is_ok();
                if sent {
                    wake();
                }
                sent
            };
            let ended = capture(&control, &started, &partial);
            if control() != Mode::Cancel {
                let _ = tx.try_send(ended);
                wake();
            }
        })
        .map_err(|_| CaptureError::Failed)?;
    Ok(CaptureHandle {
        events: rx,
        stop_fn: Some(Box::new(move |finish| {
            let next = if finish { Mode::Finish } else { Mode::Cancel };
            mode.store(next as u8, Ordering::Release);
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_keeps_complete_frames_across_odd_reads_and_caps_the_total() {
        for rate in [API_PCM_RATE, HEX_PCM_RATE] {
            assert_eq!(capture_rate(rate), rate);
            let mut pcm = Pcm::new(rate, 7);
            pcm.push(&[1, 2, 3]);
            assert!(!pcm.full());
            pcm.push(&[4, 5, 6, 7, 8, 9]);
            assert!(pcm.full());
            let audio = pcm.finish().unwrap();
            let wav = wav::parse_pcm16_wav(&audio.bytes).unwrap();
            assert_eq!(wav.sample_rate, rate);
            assert_eq!(wav.pcm, [1, 2, 3, 4, 5, 6]);
            assert_eq!(audio.canonical_wav, rate == HEX_PCM_RATE);
        }
        assert_eq!(
            byte_limit(HEX_PCM_RATE, usize::MAX),
            super::super::HEX_MAX_PCM_BYTES
        );
        assert_eq!(Pcm::new(API_PCM_RATE, 1).finish(), Err(CaptureError::Empty));
    }

    #[test]
    fn recorder_preamble_accepts_pcm_in_the_same_read_and_rejects_bad_status() {
        assert_eq!(worker_payload(&[WORKER_READY]), Ok([].as_slice()));
        assert_eq!(
            worker_payload(&[WORKER_READY, 0x4a, 0x01]),
            Ok([0x4a, 0x01].as_slice())
        );
        assert_eq!(worker_payload(&[]), Err(CaptureError::Failed));
        assert_eq!(worker_payload(&[0x4a]), Err(CaptureError::Failed));
    }

    #[test]
    fn a_partial_final_frame_is_discarded_and_shutdown_overrides_finish() {
        let mut pcm = Pcm::new(API_PCM_RATE, 20);
        pcm.push(&[1, 2, 3]);
        assert_eq!(pcm.finish().unwrap().bytes[44..], [1, 2]);
        assert!(Mode::read(Mode::Record as u8, false) == Mode::Record);
        assert!(Mode::read(Mode::Finish as u8, false) == Mode::Finish);
        assert!(Mode::read(Mode::Cancel as u8, false) == Mode::Cancel);
        assert!(Mode::read(Mode::Finish as u8, true) == Mode::Cancel);
    }
}
