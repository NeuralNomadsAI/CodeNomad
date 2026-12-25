#![cfg(windows)]

// Keep the real capture and playback loops; substitute only WinMM calls.
extern crate self as windows_sys;
extern crate windows_sys as win32;
#[allow(dead_code, unused_imports)]
#[path = "../src"]
mod audio_src {
    pub mod audio;
}
use audio_src::audio;

#[allow(non_snake_case)]
mod Win32 {
    pub use win32::Win32::System;
    pub mod Foundation {
        pub use win32::Win32::Foundation::HANDLE;
        pub unsafe fn CloseHandle(handle: HANDLE) -> i32 {
            assert_ne!(
                super::Media::Audio::EVENT.get(),
                handle as usize,
                "device still open"
            );
            unsafe { win32::Win32::Foundation::CloseHandle(handle) }
        }
    }
    pub mod Media {
        pub use win32::Win32::Media::{MMSYSERR_NOERROR, Multimedia};
        pub mod Audio {
            use std::cell::Cell;
            pub use win32::Win32::Media::Audio::{
                HWAVEIN, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
            };
            #[derive(Clone, Copy, PartialEq)]
            pub enum Mode {
                Normal,
                Requeue,
                Prepare,
                Write,
                Pending,
                Reset,
                Stuck,
                RefuseShutdown,
                RefuseClose,
                RefuseFirstRelease,
            }
            thread_local! {
                pub static MODE: Cell<Mode> = const { Cell::new(Mode::Normal) };
                pub static CLOSED: Cell<bool> = const { Cell::new(false) };
                pub static EVENT: Cell<usize> = const { Cell::new(0) };
                pub static RELEASES: Cell<Vec<u32>> = const { Cell::new(Vec::new()) };
                static SUBMISSIONS: Cell<usize> = const { Cell::new(0) };
                static PREPARED: Cell<usize> = const { Cell::new(0) };
                pub static PLAYING: Cell<bool> = const { Cell::new(false) };
            }
            pub unsafe fn waveInGetNumDevs() -> u32 {
                1
            }
            pub use waveInGetNumDevs as waveOutGetNumDevs;
            pub unsafe fn waveInOpen(
                handle: &mut HWAVEIN,
                _: u32,
                _: &WAVEFORMATEX,
                event: usize,
                _: usize,
                _: u32,
            ) -> u32 {
                SUBMISSIONS.set(0);
                PREPARED.set(0);
                PLAYING.set(false);
                CLOSED.set(false);
                EVENT.set(event);
                RELEASES.set(Vec::new());
                *handle = std::ptr::dangling_mut();
                0
            }
            pub use waveInOpen as waveOutOpen;
            pub unsafe fn waveInClose(_: HWAVEIN) -> u32 {
                if matches!(MODE.get(), Mode::RefuseShutdown | Mode::RefuseClose) {
                    return 1;
                }
                if MODE.get() != Mode::RefuseFirstRelease {
                    assert_eq!(PREPARED.get(), usize::from(PLAYING.get()));
                }
                EVENT.set(0);
                PREPARED.set(0);
                PLAYING.set(false);
                CLOSED.set(true);
                0
            }
            pub use waveInClose as waveOutClose;
            pub unsafe fn waveInReset(_: HWAVEIN) -> u32 {
                0
            }
            pub unsafe fn waveOutReset(_: HWAVEOUT) -> u32 {
                if matches!(MODE.get(), Mode::Stuck | Mode::RefuseShutdown) {
                    return 1;
                }
                // Refuse the flush, then allow shutdown to reclaim the pending buffer.
                if MODE.get() == Mode::Reset {
                    MODE.set(Mode::Normal);
                    return 1;
                }
                PLAYING.set(false);
                0
            }
            pub use waveInReset as waveInStart;
            pub use waveInReset as waveInStop;
            pub unsafe fn waveInPrepareHeader(_: HWAVEIN, _: *mut WAVEHDR, _: u32) -> u32 {
                if MODE.get() == Mode::Prepare {
                    return 1;
                }
                PREPARED.set(PREPARED.get() + 1);
                0
            }
            pub use waveInPrepareHeader as waveOutPrepareHeader;
            pub unsafe fn waveInUnprepareHeader(_: HWAVEIN, hdr: *mut WAVEHDR, _: u32) -> u32 {
                if MODE.get() == Mode::RefuseShutdown {
                    return 1;
                }
                assert!(!PLAYING.get(), "driver still owns the buffer");
                if MODE.get() == Mode::RefuseFirstRelease {
                    let mut attempts = RELEASES.take();
                    attempts.push(unsafe { (*hdr).dwBufferLength });
                    let first = attempts.len() == 1;
                    RELEASES.set(attempts);
                    if first {
                        return 1;
                    }
                }
                PREPARED.set(PREPARED.get() - 1);
                0
            }
            pub use waveInUnprepareHeader as waveOutUnprepareHeader;
            pub unsafe fn waveOutWrite(_: HWAVEOUT, hdr: *mut WAVEHDR, _: u32) -> u32 {
                match MODE.get() {
                    Mode::Write => return 1,
                    Mode::Reset
                    | Mode::Pending
                    | Mode::Stuck
                    | Mode::RefuseShutdown
                    | Mode::RefuseClose
                    | Mode::RefuseFirstRelease => PLAYING.set(true),
                    _ => unsafe {
                        (*hdr).dwFlags = WHDR_DONE;
                    },
                }
                0
            }
            pub unsafe fn waveInAddBuffer(_: HWAVEIN, hdr: *mut WAVEHDR, _: u32) -> u32 {
                let i = SUBMISSIONS.get();
                SUBMISSIONS.set(i + 1);
                if i >= 4 && MODE.get() == Mode::Requeue {
                    return 1;
                }
                // Only the first four buffers have completed at the next poll.
                unsafe {
                    (*hdr).dwFlags = if i < 4 { WHDR_DONE } else { 0 };
                    (*hdr).dwBytesRecorded = if i < 4 { 2 } else { 0 };
                }
                0
            }
        }
    }
}

use Win32::Media::Audio::*;
use audio::{OutputStreamCmd as Cmd, RecordControl, RecordError};

#[test]
fn failed_requeue_does_not_publish_partial_dictation() {
    for fail in [false, true] {
        MODE.set(if fail { Mode::Requeue } else { Mode::Normal });
        let mut commands = [
            RecordControl::Record,
            RecordControl::Record,
            RecordControl::Finish,
        ]
        .into_iter();
        let result = audio::record_pcm16_mono(8000, 100, |_| commands.next().unwrap(), |_| {});
        assert!(CLOSED.get());
        if fail {
            assert_eq!(result, Err(RecordError::Failed));
        } else {
            assert_eq!(result, Ok((vec![0; 8], 8000)));
        }
    }
}

#[test]
fn failed_requeue_stops_live_input_with_device_error() {
    for fail in [false, true] {
        MODE.set(if fail { Mode::Requeue } else { Mode::Normal });
        let mut chunks = 0;
        let result = audio::stream_pcm16_mono_input(16000, |bytes| {
            if bytes.is_empty() {
                return false;
            }
            chunks += 1;
            true
        });
        assert_eq!(chunks, if fail { 1 } else { 4 });
        assert!(CLOSED.get());
        assert_eq!(result.is_err(), fail);
    }
}

fn output(mode: Mode) -> (Result<(), ()>, usize) {
    MODE.set(mode);
    let mut cmds = [Cmd::Chunk(vec![0; 4800]), Cmd::Idle, Cmd::Flush, Cmd::Close].into_iter();
    let mut played = 0;
    let mut playing = false;
    let result = audio::stream_pcm16_mono_output(
        24000,
        || cmds.next().unwrap(),
        |active| playing = active,
        |n| played += n,
    );
    assert!(!playing);
    assert!(CLOSED.get());
    (result, played)
}

#[test]
fn live_output_reports_rejected_audio() {
    assert_eq!(output(Mode::Normal), (Ok(()), 4800));
    assert_eq!(output(Mode::Write), (Err(()), 0));
    assert_eq!(output(Mode::Prepare), (Err(()), 0));
}

#[test]
fn failed_reset_is_not_a_successful_flush() {
    assert_eq!(output(Mode::Pending), (Ok(()), 0));
    assert_eq!(output(Mode::Reset), (Err(()), 0));
    assert_eq!(output(Mode::Stuck), (Err(()), 0));
}

#[test]
fn cancelled_pcm_keeps_the_callback_alive_when_shutdown_fails() {
    for mode in [
        Mode::Pending,
        Mode::Reset,
        Mode::RefuseFirstRelease,
        Mode::RefuseClose,
        Mode::RefuseShutdown,
    ] {
        MODE.set(mode);
        let result = audio::play_pcm16(16000, 1, &[0; 8], || PLAYING.get());
        assert_eq!(result.is_ok(), mode == Mode::Pending);
        assert_eq!(
            CLOSED.get(),
            !matches!(mode, Mode::RefuseClose | Mode::RefuseShutdown)
        );
        if !CLOSED.get() {
            // End the simulated device's ownership of the real test event.
            unsafe { win32::Win32::Foundation::CloseHandle(EVENT.take() as _) };
        }
    }
}

#[test]
fn closing_stream_attempts_every_release_after_the_first_refusal() {
    MODE.set(Mode::RefuseFirstRelease);
    let mut commands = [2, 4, 6].into_iter().map(|n| Cmd::Chunk(vec![0; n]));
    let result = audio::stream_pcm16_mono_output(
        24000,
        || commands.next().unwrap_or(Cmd::Close),
        |_| {},
        |_| panic!("pending buffer counted as played"),
    );
    assert_eq!(RELEASES.take(), [2, 4, 6]);
    assert!(CLOSED.get());
    assert_eq!(result, Err(()));
}
