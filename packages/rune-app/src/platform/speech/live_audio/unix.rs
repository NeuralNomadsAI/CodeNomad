mod commands;
#[cfg(test)]
mod tests;

use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{Wake, bounded};

#[cfg(not(test))]
pub(super) use commands::available;
use commands::{play_cmd, record_cmd};

use super::super::CaptureError;
use super::{
    LiveAudioEvent, LiveAudioHandle, LiveOutputCommand, echo::Echo, pcm16_rms, send_event,
    zero_pcm_base64,
};

#[allow(clippy::too_many_arguments)]
fn stream_input(
    mut input: impl Read,
    chunk_bytes: usize,
    stopped: impl Fn() -> bool,
    clean: impl Fn(&[u8], bool) -> Vec<u8>,
    muted: &AtomicBool,
    send_silence_when_muted: bool,
    level: &AtomicU32,
    mut emit: impl FnMut(LiveAudioEvent),
) {
    let mut buf = vec![0u8; chunk_bytes];
    let mut carried = 0;
    while !stopped() {
        let n = match input.read(&mut buf[carried..]) {
            Ok(0) => break,
            Ok(n) => carried + n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let aligned = n & !1;
        let muted = muted.load(Ordering::Acquire);
        let pcm = clean(&buf[..aligned], muted);
        if muted {
            level.store(0.0f32.to_bits(), Ordering::Relaxed);
            if send_silence_when_muted && !pcm.is_empty() {
                emit(LiveAudioEvent::InputPcm {
                    pcm_base64: zero_pcm_base64(pcm.len()),
                    rms: 0.0,
                });
            }
        } else if !pcm.is_empty() {
            let rms = pcm16_rms(&pcm);
            level.store(rms.to_bits(), Ordering::Relaxed);
            emit(LiveAudioEvent::InputPcm {
                pcm_base64: STANDARD.encode(pcm),
                rms,
            });
        }
        // A pipe read can split a sample. Never carry microphone data across unmute.
        carried = n - aligned;
        if carried != 0 {
            buf[0] = if muted { 0 } else { buf[aligned] };
        }
    }
    if !stopped() {
        emit(LiveAudioEvent::Error(CaptureError::Failed));
    }
}

pub(super) fn start(
    input_rate: u32,
    output_rate: u32,
    send_silence_when_muted: bool,
    wake: Wake,
) -> Result<LiveAudioHandle, CaptureError> {
    let Some((rec_prog, rec_args)) = record_cmd(input_rate) else {
        return Err(CaptureError::Unavailable);
    };
    let Some((play_prog, play_args)) = play_cmd(output_rate) else {
        return Err(CaptureError::Unavailable);
    };
    let mut rec_child = Command::new(rec_prog)
        .args(&rec_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| CaptureError::Unavailable)?;
    let Some(stdout) = rec_child.stdout.take() else {
        let _ = rec_child.kill();
        let _ = rec_child.wait();
        return Err(CaptureError::Failed);
    };
    let rec_child = Arc::new(Mutex::new(Some(rec_child)));
    let active_player: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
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
    let in_child = rec_child.clone();
    let chunk_bytes = (((input_rate as usize) * 2) / 50).max(320) & !1;
    std::thread::Builder::new()
        .name("rune-live-mic-unix".into())
        .spawn(move || {
            stream_input(
                stdout,
                chunk_bytes,
                || in_stop.load(Ordering::Acquire) || super::super::is_shutting_down(),
                |pcm, muted| in_echo.hear(pcm, muted),
                &in_muted,
                send_silence_when_muted,
                &in_level,
                |event| {
                    send_event(&in_tx, event);
                    in_wake();
                },
            );
            if let Some(mut c) = in_child.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        })
        .map_err(|_| CaptureError::Failed)?;

    let kill_shared_player = |slot: &Mutex<Option<std::process::Child>>| {
        if let Some(mut c) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            drop(c.stdin.take());
            let _ = c.kill();
            let _ = c.wait();
        }
    };

    let out_tx = event_tx.clone();
    let out_stop = stop.clone();
    let out_wake = wake.clone();
    let out_player = active_player.clone();
    let out_played = played_bytes.clone();
    let out_gen = flush_generation.clone();
    let bytes_per_sec = ((output_rate as f64) * 2.0).max(1.0);
    std::thread::Builder::new()
        .name("rune-live-spk-unix".into())
        .spawn(move || {
            let mut seen_gen = out_gen.load(Ordering::Acquire);
            let mut player_stdin: Option<std::process::ChildStdin> = None;
            let mut playing = false;
            let mut burst_start: Option<std::time::Instant> = None;
            let mut burst_end: Option<std::time::Instant> = None;
            let mut burst_written: u64 = 0;
            let mut burst_accounted: u64 = 0;

            let account_elapsed = |start: Option<std::time::Instant>,
                                   written: u64,
                                   accounted: &mut u64,
                                   played: &AtomicU64| {
                let Some(started) = start else { return };
                let elapsed_bytes =
                    ((started.elapsed().as_secs_f64() * bytes_per_sec).floor() as u64).min(written);
                if elapsed_bytes > *accounted {
                    let delta = elapsed_bytes - *accounted;
                    *accounted = elapsed_bytes;
                    played.fetch_add(delta, Ordering::AcqRel);
                }
            };

            loop {
                if out_stop.load(Ordering::Acquire) || super::super::is_shutting_down() {
                    break;
                }
                let current_gen = out_gen.load(Ordering::Acquire);
                if current_gen != seen_gen {
                    seen_gen = current_gen;
                    echo.flush();
                    account_elapsed(
                        burst_start,
                        burst_written,
                        &mut burst_accounted,
                        &out_played,
                    );
                    player_stdin = None;
                    kill_shared_player(&out_player);
                    burst_start = None;
                    burst_end = None;
                    burst_written = 0;
                    burst_accounted = 0;
                    if playing {
                        playing = false;
                        let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                        out_wake();
                    }
                }

                account_elapsed(
                    burst_start,
                    burst_written,
                    &mut burst_accounted,
                    &out_played,
                );
                if playing
                    && burst_end.is_some_and(|end| std::time::Instant::now() >= end)
                    && output_rx.is_empty()
                {
                    playing = false;
                    burst_start = None;
                    burst_end = None;
                    burst_written = 0;
                    burst_accounted = 0;
                    let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                    out_wake();
                }

                let cmd = match output_rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(codenomad_client::TryRecvError::Closed) => break,
                    Err(codenomad_client::TryRecvError::Empty) => {
                        std::thread::sleep(std::time::Duration::from_millis(15));
                        None
                    }
                };

                let Some(cmd) = cmd else { continue };
                match cmd {
                    LiveOutputCommand::Chunk { generation, bytes } => {
                        if generation != out_gen.load(Ordering::Acquire) {
                            continue;
                        }
                        if player_stdin.is_none() {
                            if let Ok(mut child) = Command::new(play_prog)
                                .args(&play_args)
                                .stdin(Stdio::piped())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .spawn()
                            {
                                player_stdin = child.stdin.take();
                                *out_player.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                            }
                        }
                        let len = bytes.len() as u64;
                        echo.play(&bytes);
                        let wrote = player_stdin
                            .as_mut()
                            .is_some_and(|stdin| stdin.write_all(&bytes).is_ok());
                        if wrote && generation == out_gen.load(Ordering::Acquire) {
                            let now = std::time::Instant::now();
                            let dur =
                                std::time::Duration::from_secs_f64((len as f64) / bytes_per_sec);
                            if burst_start.is_none() {
                                burst_start = Some(now);
                            }
                            let base = burst_end.map_or(now, |e| e.max(now));
                            burst_end = Some(base + dur);
                            burst_written = burst_written.saturating_add(len);
                            if !playing {
                                playing = true;
                                let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(true));
                                out_wake();
                            }
                        } else {
                            echo.flush();
                            player_stdin = None;
                            kill_shared_player(&out_player);
                            burst_start = None;
                            burst_end = None;
                            burst_written = 0;
                            burst_accounted = 0;
                            if playing {
                                playing = false;
                                let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                                out_wake();
                            }
                        }
                    }
                    LiveOutputCommand::Flush => {
                        echo.flush();
                        account_elapsed(
                            burst_start,
                            burst_written,
                            &mut burst_accounted,
                            &out_played,
                        );
                        player_stdin = None;
                        kill_shared_player(&out_player);
                        burst_start = None;
                        burst_end = None;
                        burst_written = 0;
                        burst_accounted = 0;
                        if playing {
                            playing = false;
                            let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                            out_wake();
                        }
                    }
                    LiveOutputCommand::Close => break,
                }
            }
            player_stdin = None;
            let _ = player_stdin;
            kill_shared_player(&out_player);
        })
        .map_err(|_| CaptureError::Failed)?;

    let flush_player = active_player.clone();
    let flush_tx = event_tx;
    let flush_wake = wake;
    Ok(LiveAudioHandle {
        events: event_rx,
        muted,
        input_level,
        output_level,
        played_bytes,
        flush_generation,
        output_tx,
        flush_hook: Some(Box::new(move || {
            if let Some(mut c) = flush_player
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                let _ = c.kill();
                let _ = c.wait();
            }
            let _ = flush_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
            flush_wake();
        })),
        close_fn: Some(Box::new(move || {
            stop.store(true, Ordering::Release);
            if let Some(mut c) = active_player
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                let _ = c.kill();
                let _ = c.wait();
            }
            if let Some(mut c) = rec_child.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        })),
    })
}
