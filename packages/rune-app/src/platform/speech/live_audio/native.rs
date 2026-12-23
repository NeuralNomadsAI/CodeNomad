use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{Wake, bounded};
#[cfg(windows)]
use codenomad_host_process::audio::{
    OutputStreamCmd, stream_pcm16_mono_input, stream_pcm16_mono_output,
};

use super::super::CaptureError;
#[cfg(target_os = "android")]
use super::android::Echo;
#[cfg(not(target_os = "android"))]
use super::echo::Echo;
#[cfg(not(windows))]
use super::{super::device, OutputStreamCmd};
use super::{
    LiveAudioEvent, LiveAudioHandle, LiveOutputCommand, pcm16_rms, send_event, zero_pcm_base64,
};

#[cfg(not(windows))]
fn stream_pcm16_mono_input(
    rate: u32,
    on_chunk: impl FnMut(&[u8]) -> bool,
) -> Result<(), CaptureError> {
    device::stream_input(rate, true, on_chunk)
}

#[cfg(not(windows))]
fn stream_pcm16_mono_output(
    rate: u32,
    next_cmd: impl FnMut() -> OutputStreamCmd,
    on_playing: impl FnMut(bool),
    on_played: impl FnMut(usize),
) -> Result<(), CaptureError> {
    device::stream_output(rate, true, next_cmd, on_playing, on_played)
}

pub(super) fn start(
    input_rate: u32,
    output_rate: u32,
    send_silence_when_muted: bool,
    wake: Wake,
) -> Result<LiveAudioHandle, CaptureError> {
    #[cfg(windows)]
    if !codenomad_host_process::audio::input_available()
        || !codenomad_host_process::audio::output_available()
    {
        return Err(CaptureError::Unavailable);
    }
    let (event_tx, event_rx) = bounded(128);
    let (output_tx, output_rx) = bounded::<LiveOutputCommand>(128);
    let muted = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let input_level = Arc::new(AtomicU32::new(0));
    let output_level = Arc::new(AtomicU32::new(0));
    let played_bytes = Arc::new(AtomicU64::new(0));
    let flush_generation = Arc::new(AtomicU64::new(0));
    let echo = Echo::new(input_rate, output_rate);

    let in_echo = echo.clone();
    let in_tx = event_tx.clone();
    let in_muted = muted.clone();
    let in_stop = stop.clone();
    let in_level = input_level.clone();
    let in_wake = wake.clone();
    std::thread::Builder::new()
        .name("rune-live-mic".into())
        .spawn(move || {
            let res = stream_pcm16_mono_input(input_rate, |pcm| {
                if in_stop.load(Ordering::Acquire) || super::super::is_shutting_down() {
                    return false;
                }
                if pcm.is_empty() {
                    return true;
                }
                let muted = in_muted.load(Ordering::Acquire);
                let pcm = in_echo.hear(pcm, muted);
                if pcm.is_empty() {
                    return true;
                }
                if muted {
                    in_level.store(0.0f32.to_bits(), Ordering::Relaxed);
                    if send_silence_when_muted {
                        let _ = in_tx.try_send(LiveAudioEvent::InputPcm {
                            pcm_base64: zero_pcm_base64(pcm.len()),
                            rms: 0.0,
                        });
                        in_wake();
                    }
                    return true;
                }
                let rms = pcm16_rms(&pcm);
                in_level.store(rms.to_bits(), Ordering::Relaxed);
                let pcm_base64 = STANDARD.encode(pcm);
                let _ = in_tx.try_send(LiveAudioEvent::InputPcm { pcm_base64, rms });
                in_wake();
                true
            });
            #[cfg(windows)]
            let res = res.map_err(|()| CaptureError::Failed);
            if let Err(error) = res
                && !in_stop.load(Ordering::Acquire)
            {
                send_event(&in_tx, LiveAudioEvent::Error(error));
                in_wake();
            }
        })
        .map_err(|_| CaptureError::Failed)?;

    let out_tx = event_tx;
    let out_stop = stop.clone();
    let out_wake = wake;
    let out_played = played_bytes.clone();
    let out_gen = flush_generation.clone();
    std::thread::Builder::new()
        .name("rune-live-spk".into())
        .spawn(move || {
            let mut seen_gen = out_gen.load(Ordering::Acquire);
            let res = stream_pcm16_mono_output(
                output_rate,
                || {
                    if out_stop.load(Ordering::Acquire) || super::super::is_shutting_down() {
                        return OutputStreamCmd::Close;
                    }
                    let current_gen = out_gen.load(Ordering::Acquire);
                    if current_gen != seen_gen {
                        seen_gen = current_gen;
                        echo.flush();
                        return OutputStreamCmd::Flush;
                    }
                    loop {
                        match output_rx.try_recv() {
                            Ok(LiveOutputCommand::Chunk { generation, bytes }) => {
                                if generation == seen_gen {
                                    echo.play(&bytes);
                                    return OutputStreamCmd::Chunk(bytes);
                                }
                            }
                            Ok(LiveOutputCommand::Flush) => {
                                echo.flush();
                                return OutputStreamCmd::Flush;
                            }
                            Ok(LiveOutputCommand::Close)
                            | Err(codenomad_client::TryRecvError::Closed) => {
                                return OutputStreamCmd::Close;
                            }
                            Err(codenomad_client::TryRecvError::Empty) => {
                                return OutputStreamCmd::Idle;
                            }
                        }
                    }
                },
                |playing| {
                    let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(playing));
                    out_wake();
                },
                |n| {
                    out_played.fetch_add(n as u64, Ordering::AcqRel);
                },
            );
            if res.is_err() && !out_stop.load(Ordering::Acquire) {
                send_event(&out_tx, LiveAudioEvent::Error(CaptureError::Failed));
                out_wake();
            }
        })
        .map_err(|_| CaptureError::Failed)?;

    Ok(LiveAudioHandle {
        events: event_rx,
        muted,
        input_level,
        output_level,
        played_bytes,
        flush_generation,
        output_tx,
        flush_hook: None,
        close_fn: Some(Box::new(move || {
            stop.store(true, Ordering::Release);
        })),
    })
}
