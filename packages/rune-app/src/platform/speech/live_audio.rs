//! Real-time full-duplex PCM16 streaming audio for Live Voice Conversation
//! (Windows `winmm` streaming, Unix native CLI pipes, Web `AudioContext`, and test mock).
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

#[cfg(not(mobile))]
use base64::{Engine as _, engine::general_purpose::STANDARD};
#[cfg(not(mobile))]
use codenomad_client::bounded;
use codenomad_client::{Receiver, Sender, Wake};

use super::CaptureError;

// Constructed on desktop and web; matched cross-platform.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub enum LiveAudioEvent {
    InputPcm { pcm_base64: String, rms: f32 },
    PlaybackChanged(bool),
    Error(CaptureError),
}

#[allow(dead_code)]
pub(crate) enum LiveOutputCommand {
    Chunk { generation: u64, bytes: Vec<u8> },
    Flush,
    Close,
}

pub struct LiveAudioHandle {
    pub events: Receiver<LiveAudioEvent>,
    muted: Arc<AtomicBool>,
    input_level: Arc<AtomicU32>,
    output_level: Arc<AtomicU32>,
    played_bytes: Arc<AtomicU64>,
    flush_generation: Arc<AtomicU64>,
    output_tx: Sender<LiveOutputCommand>,
    flush_hook: Option<Box<dyn Fn()>>,
    close_fn: Option<Box<dyn FnOnce()>>,
}

impl LiveAudioHandle {
    pub fn play_pcm(&self, pcm_bytes: Vec<u8>) -> bool {
        if pcm_bytes.is_empty() {
            return true;
        }
        let rms = pcm16_rms(&pcm_bytes);
        self.output_level.store(rms.to_bits(), Ordering::Relaxed);
        let generation = self.flush_generation.load(Ordering::Acquire);
        self.output_tx
            .try_send(LiveOutputCommand::Chunk {
                generation,
                bytes: pcm_bytes,
            })
            .is_ok()
    }

    pub fn flush_playback(&self) {
        self.flush_generation.fetch_add(1, Ordering::AcqRel);
        self.output_level.store(0.0f32.to_bits(), Ordering::Relaxed);
        if let Some(hook) = &self.flush_hook {
            hook();
        }
        let _ = self.output_tx.try_send(LiveOutputCommand::Flush);
    }

    pub fn played_bytes(&self) -> u64 {
        self.played_bytes.load(Ordering::Acquire)
    }

    pub fn reset_played_bytes(&self) {
        self.played_bytes.store(0, Ordering::Release);
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Release);
        if muted {
            self.input_level.store(0.0f32.to_bits(), Ordering::Relaxed);
        }
    }

    pub fn activity_level(&self, playing: bool) -> f32 {
        let bits = if playing {
            self.output_level.load(Ordering::Relaxed)
        } else {
            self.input_level.load(Ordering::Relaxed)
        };
        f32::from_bits(bits).clamp(0.0, 1.0)
    }

    pub fn close(&mut self) {
        self.flush_generation.fetch_add(1, Ordering::AcqRel);
        if let Some(hook) = &self.flush_hook {
            hook();
        }
        let _ = self.output_tx.try_send(LiveOutputCommand::Close);
        self.output_tx.close();
        if let Some(close) = self.close_fn.take() {
            close();
        }
    }
}

impl Drop for LiveAudioHandle {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn pcm16_rms(pcm: &[u8]) -> f32 {
    let samples = pcm.len() / 2;
    if samples == 0 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for pair in pcm.as_chunks::<2>().0 {
        let sample = i16::from_le_bytes([pair[0], pair[1]]) as f64 / 32768.0;
        sum += sample * sample;
    }
    ((sum / samples as f64).sqrt() as f32 * 4.0).clamp(0.0, 1.0)
}

#[cfg(not(mobile))]
fn zero_pcm_base64(byte_len: usize) -> String {
    let aligned = (byte_len & !1).max(2);
    STANDARD.encode(vec![0u8; aligned])
}

#[cfg(not(mobile))]
fn send_event(tx: &Sender<LiveAudioEvent>, event: LiveAudioEvent) {
    if matches!(event, LiveAudioEvent::Error(_)) {
        // Other producers keep the channel open, so the consumer needs the terminal event.
        let _ = tx.force_send(event);
    } else {
        let _ = tx.try_send(event);
    }
}

#[cfg(test)]
pub(crate) mod test_mock {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    pub(crate) struct MockLiveAudioState {
        pub event_tx: Sender<LiveAudioEvent>,
        pub played_bytes: Arc<AtomicU64>,
        pub flush_count: Arc<AtomicU32>,
    }

    static SERIALIZE: Mutex<()> = Mutex::new(());
    static NEXT: Mutex<Option<(Receiver<LiveAudioEvent>, Arc<AtomicU64>, Arc<AtomicU32>)>> =
        Mutex::new(None);

    pub(crate) struct LiveAudioMockGuard {
        _lock: MutexGuard<'static, ()>,
    }

    impl Drop for LiveAudioMockGuard {
        fn drop(&mut self) {
            *NEXT.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    pub(crate) fn install_mock() -> (LiveAudioMockGuard, MockLiveAudioState) {
        let lock = SERIALIZE.lock().unwrap_or_else(|e| e.into_inner());
        let (event_tx, event_rx) = bounded(64);
        let played_bytes = Arc::new(AtomicU64::new(0));
        let flush_count = Arc::new(AtomicU32::new(0));
        *NEXT.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((event_rx, played_bytes.clone(), flush_count.clone()));
        (
            LiveAudioMockGuard { _lock: lock },
            MockLiveAudioState {
                event_tx,
                played_bytes,
                flush_count,
            },
        )
    }

    pub(super) fn take_mock() -> Option<LiveAudioHandle> {
        let (events, played_bytes, flushes) = NEXT.lock().unwrap().take()?;
        let (output_tx, output_rx) = bounded::<LiveOutputCommand>(64);
        let muted = Arc::new(AtomicBool::new(false));
        let input_level = Arc::new(AtomicU32::new(0));
        let output_level = Arc::new(AtomicU32::new(0));
        let flush_generation = Arc::new(AtomicU64::new(0));
        let flushes_hook = flushes.clone();
        std::thread::spawn(move || {
            while let Ok(cmd) = output_rx.recv_blocking() {
                match cmd {
                    LiveOutputCommand::Chunk { .. } | LiveOutputCommand::Flush => {}
                    LiveOutputCommand::Close => break,
                }
            }
        });
        Some(LiveAudioHandle {
            events,
            muted,
            input_level,
            output_level,
            played_bytes,
            flush_generation,
            output_tx,
            flush_hook: Some(Box::new(move || {
                flushes_hook.fetch_add(1, Ordering::AcqRel);
            })),
            close_fn: None,
        })
    }
}

pub fn live_audio_available() -> bool {
    #[cfg(all(unix, not(mobile), not(test)))]
    {
        return super::microphone_available()
            && super::playback_available()
            && unix_impl::available();
    }
    #[allow(unreachable_code)]
    {
        super::microphone_available() && super::playback_available()
    }
}

pub fn start_live_audio(
    input_rate: u32,
    output_rate: u32,
    send_silence_when_muted: bool,
    wake: Wake,
) -> Result<LiveAudioHandle, CaptureError> {
    #[cfg(test)]
    if let Some(handle) = test_mock::take_mock() {
        let _ = (input_rate, output_rate, send_silence_when_muted, wake);
        return Ok(handle);
    }
    #[cfg(target_os = "windows")]
    {
        windows_impl::start(input_rate, output_rate, send_silence_when_muted, wake)
    }
    #[cfg(all(unix, not(mobile)))]
    {
        unix_impl::start(input_rate, output_rate, send_silence_when_muted, wake)
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_impl::start(input_rate, output_rate, send_silence_when_muted, wake)
    }
    #[cfg(mobile)]
    {
        let _ = (input_rate, output_rate, send_silence_when_muted, wake);
        Err(CaptureError::Unavailable)
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::*;
    use codenomad_host_process::audio::{
        OutputStreamCmd, stream_pcm16_mono_input, stream_pcm16_mono_output,
    };

    pub(super) fn start(
        input_rate: u32,
        output_rate: u32,
        send_silence_when_muted: bool,
        wake: Wake,
    ) -> Result<LiveAudioHandle, CaptureError> {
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
                    if in_muted.load(Ordering::Acquire) {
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
                    let rms = pcm16_rms(pcm);
                    in_level.store(rms.to_bits(), Ordering::Relaxed);
                    let pcm_base64 = STANDARD.encode(pcm);
                    let _ = in_tx.try_send(LiveAudioEvent::InputPcm { pcm_base64, rms });
                    in_wake();
                    true
                });
                if res.is_err() && !in_stop.load(Ordering::Acquire) {
                    send_event(&in_tx, LiveAudioEvent::Error(CaptureError::Failed));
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
                            return OutputStreamCmd::Flush;
                        }
                        loop {
                            match output_rx.try_recv() {
                                Ok(LiveOutputCommand::Chunk { generation, bytes }) => {
                                    if generation == seen_gen {
                                        return OutputStreamCmd::Chunk(bytes);
                                    }
                                }
                                Ok(LiveOutputCommand::Flush) => return OutputStreamCmd::Flush,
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
}

#[cfg(all(unix, not(mobile)))]
mod unix_impl {
    use super::*;
    use std::{
        io::{Read, Write},
        os::unix::fs::PermissionsExt,
        process::{Command, Stdio},
        sync::Mutex,
    };

    fn has_binary(name: &str) -> bool {
        let Some(path) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&path).any(|dir| {
            std::fs::metadata(dir.join(name))
                .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        })
    }

    fn record_cmd(rate: u32) -> Option<(&'static str, Vec<String>)> {
        let rate_str = rate.to_string();
        #[cfg(target_os = "macos")]
        if has_binary("rec") {
            return Some((
                "rec",
                vec![
                    "-q".into(),
                    "-t".into(),
                    "raw".into(),
                    "-b".into(),
                    "16".into(),
                    "-e".into(),
                    "signed-integer".into(),
                    "-c".into(),
                    "1".into(),
                    "-r".into(),
                    rate_str,
                    "-".into(),
                ],
            ));
        }
        #[cfg(not(target_os = "macos"))]
        {
            if has_binary("parec") {
                return Some((
                    "parec",
                    vec![
                        "--format=s16le".into(),
                        format!("--rate={rate_str}"),
                        "--channels=1".into(),
                        "--raw".into(),
                    ],
                ));
            }
            if has_binary("pw-record") {
                return Some((
                    "pw-record",
                    vec![
                        "--format".into(),
                        "s16".into(),
                        "--rate".into(),
                        rate_str,
                        "--channels".into(),
                        "1".into(),
                        "-".into(),
                    ],
                ));
            }
            if has_binary("arecord") {
                return Some((
                    "arecord",
                    vec![
                        "-q".into(),
                        "-f".into(),
                        "S16_LE".into(),
                        "-r".into(),
                        rate_str,
                        "-c".into(),
                        "1".into(),
                        "-t".into(),
                        "raw".into(),
                        "-".into(),
                    ],
                ));
            }
        }
        None
    }

    fn play_cmd(rate: u32) -> Option<(&'static str, Vec<String>)> {
        let rate_str = rate.to_string();
        if has_binary("play") {
            return Some((
                "play",
                vec![
                    "-q".into(),
                    "-t".into(),
                    "raw".into(),
                    "-b".into(),
                    "16".into(),
                    "-e".into(),
                    "signed-integer".into(),
                    "-c".into(),
                    "1".into(),
                    "-r".into(),
                    rate_str,
                    "-".into(),
                ],
            ));
        }
        if has_binary("paplay") {
            return Some((
                "paplay",
                vec![
                    "--raw".into(),
                    "--format=s16le".into(),
                    format!("--rate={rate_str}"),
                    "--channels=1".into(),
                ],
            ));
        }
        if has_binary("pw-play") {
            return Some((
                "pw-play",
                vec![
                    "--format".into(),
                    "s16".into(),
                    "--rate".into(),
                    rate_str,
                    "--channels".into(),
                    "1".into(),
                    "-".into(),
                ],
            ));
        }
        if has_binary("aplay") {
            return Some((
                "aplay",
                vec![
                    "-q".into(),
                    "-f".into(),
                    "S16_LE".into(),
                    "-r".into(),
                    rate_str,
                    "-c".into(),
                    "1".into(),
                    "-t".into(),
                    "raw".into(),
                    "-".into(),
                ],
            ));
        }
        None
    }

    pub(super) fn available() -> bool {
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *AVAILABLE.get_or_init(|| record_cmd(16_000).is_some() && play_cmd(24_000).is_some())
    }

    fn stream_input(
        mut input: impl Read,
        chunk_bytes: usize,
        stopped: impl Fn() -> bool,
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
            if muted {
                level.store(0.0f32.to_bits(), Ordering::Relaxed);
                if send_silence_when_muted && aligned != 0 {
                    emit(LiveAudioEvent::InputPcm {
                        pcm_base64: zero_pcm_base64(aligned),
                        rms: 0.0,
                    });
                }
            } else if aligned != 0 {
                let pcm = &buf[..aligned];
                let rms = pcm16_rms(pcm);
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

    #[test]
    fn pipe_streams_complete_samples_before_unexpected_eof() {
        let mut events = Vec::new();
        stream_input(
            (&[1, 2, 3][..]).chain(&[4, 5, 6][..]),
            320,
            || false,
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
                    let elapsed_bytes = ((started.elapsed().as_secs_f64() * bytes_per_sec).floor()
                        as u64)
                        .min(written);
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
                                    *out_player.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some(child);
                                }
                            }
                            let len = bytes.len() as u64;
                            let wrote = player_stdin
                                .as_mut()
                                .is_some_and(|stdin| stdin.write_all(&bytes).is_ok());
                            if wrote && generation == out_gen.load(Ordering::Acquire) {
                                let now = std::time::Instant::now();
                                let dur = std::time::Duration::from_secs_f64(
                                    (len as f64) / bytes_per_sec,
                                );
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
}

#[cfg(target_arch = "wasm32")]
mod web_impl {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    use wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{
        AudioBufferSourceNode, AudioContext, AudioContextOptions, AudioProcessingEvent,
        MediaStream, MediaStreamAudioSourceNode, MediaStreamConstraints, MediaStreamTrack,
        ScriptProcessorNode,
    };

    fn downsample_f32_to_pcm16(samples: &[f32], src_rate: f32, dst_rate: u32) -> Vec<u8> {
        if samples.is_empty() || src_rate <= 0.0 || dst_rate == 0 {
            return Vec::new();
        }
        let ratio = (src_rate / dst_rate as f32).max(0.1);
        let out_len = ((samples.len() as f32) / ratio).floor() as usize;
        let mut out = Vec::with_capacity(out_len * 2);
        for i in 0..out_len {
            let pos = (i as f32) * ratio;
            let idx = (pos as usize).min(samples.len() - 1);
            let s = samples[idx].clamp(-1.0, 1.0);
            let sample = (s * 32767.0).round() as i16;
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    pub(super) fn start(
        input_rate: u32,
        output_rate: u32,
        send_silence_when_muted: bool,
        wake: Wake,
    ) -> Result<LiveAudioHandle, CaptureError> {
        let window = web_sys::window().ok_or(CaptureError::Unavailable)?;
        if !window.is_secure_context() {
            return Err(CaptureError::Unavailable);
        }
        let devices = window
            .navigator()
            .media_devices()
            .map_err(|_| CaptureError::Unavailable)?;
        let constraints = MediaStreamConstraints::new();
        let audio_opts = js_sys::Object::new();
        let _ = js_sys::Reflect::set(
            &audio_opts,
            &JsValue::from_str("echoCancellation"),
            &JsValue::TRUE,
        );
        let _ = js_sys::Reflect::set(
            &audio_opts,
            &JsValue::from_str("channelCount"),
            &JsValue::from_f64(1.0),
        );
        constraints.set_audio(&audio_opts);
        let promise = devices
            .get_user_media_with_constraints(&constraints)
            .map_err(|_| CaptureError::Unavailable)?;

        let opts = AudioContextOptions::new();
        opts.set_sample_rate(output_rate as f32);
        let ctx = AudioContext::new_with_context_options(&opts)
            .or_else(|_| AudioContext::new())
            .map_err(|_| CaptureError::Unavailable)?;

        let (event_tx, event_rx) = bounded(128);
        let (output_tx, output_rx) = bounded::<LiveOutputCommand>(128);
        let muted = Arc::new(AtomicBool::new(false));
        let closed = Rc::new(RefCell::new(false));
        let input_level = Arc::new(AtomicU32::new(0));
        let output_level = Arc::new(AtomicU32::new(0));
        let played_bytes = Arc::new(AtomicU64::new(0));
        let flush_generation = Arc::new(AtomicU64::new(0));

        struct ScheduledSource {
            id: u64,
            node: AudioBufferSourceNode,
            start_time: f64,
            end_time: f64,
            byte_len: u64,
            _onended: Closure<dyn FnMut(web_sys::Event)>,
        }

        struct WebLiveState {
            ctx: Option<AudioContext>,
            stream: Option<MediaStream>,
            source: Option<MediaStreamAudioSourceNode>,
            processor: Option<ScriptProcessorNode>,
            _onprocess: Option<Closure<dyn FnMut(AudioProcessingEvent)>>,
            active_sources: Vec<ScheduledSource>,
            next_source_id: u64,
            next_start_time: f64,
        }

        impl WebLiveState {
            #[allow(deprecated)]
            fn flush_sources(&mut self, played_bytes: &AtomicU64) -> bool {
                let had_active = !self.active_sources.is_empty();
                let now = self.ctx.as_ref().map(|c| c.current_time()).unwrap_or(0.0);
                let mut partial_played: u64 = 0;
                for entry in self.active_sources.drain(..) {
                    let dur = (entry.end_time - entry.start_time).max(1e-6);
                    let frac = ((now - entry.start_time) / dur).clamp(0.0, 1.0);
                    partial_played = partial_played
                        .saturating_add(((entry.byte_len as f64) * frac).floor() as u64);
                    entry.node.set_onended(None);
                    let _ = entry.node.stop();
                    let _ = entry.node.disconnect();
                }
                if partial_played > 0 {
                    played_bytes.fetch_add(partial_played, Ordering::AcqRel);
                }
                self.next_start_time = 0.0;
                had_active
            }

            fn cleanup(&mut self, played_bytes: &AtomicU64) {
                let _ = self.flush_sources(played_bytes);
                if let Some(p) = self.processor.take() {
                    p.set_onaudioprocess(None);
                    let _ = p.disconnect();
                }
                if let Some(s) = self.source.take() {
                    let _ = s.disconnect();
                }
                if let Some(stream) = self.stream.take() {
                    let tracks = stream.get_tracks();
                    for i in 0..tracks.length() {
                        if let Ok(track) = tracks.get(i).dyn_into::<MediaStreamTrack>() {
                            track.stop();
                        }
                    }
                }
                if let Some(ctx) = self.ctx.take() {
                    let _ = ctx.close();
                }
                self._onprocess = None;
            }
        }

        let state = Rc::new(RefCell::new(WebLiveState {
            ctx: Some(ctx.clone()),
            stream: None,
            source: None,
            processor: None,
            _onprocess: None,
            active_sources: Vec::new(),
            next_source_id: 0,
            next_start_time: 0.0,
        }));

        let mic_state = state.clone();
        let mic_closed = closed.clone();
        let mic_muted = muted.clone();
        let mic_level = input_level.clone();
        let mic_tx = event_tx.clone();
        let mic_wake = wake.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let stream_val = match JsFuture::from(promise).await {
                Ok(v) => v,
                Err(_) => {
                    send_event(
                        &mic_tx,
                        LiveAudioEvent::Error(CaptureError::PermissionDenied),
                    );
                    mic_wake();
                    return;
                }
            };
            let Ok(stream) = stream_val.dyn_into::<MediaStream>() else {
                send_event(&mic_tx, LiveAudioEvent::Error(CaptureError::Failed));
                mic_wake();
                return;
            };
            if *mic_closed.borrow() {
                let tracks = stream.get_tracks();
                for i in 0..tracks.length() {
                    if let Ok(track) = tracks.get(i).dyn_into::<MediaStreamTrack>() {
                        track.stop();
                    }
                }
                return;
            }
            let Ok(source) = ctx.create_media_stream_source(&stream) else {
                send_event(&mic_tx, LiveAudioEvent::Error(CaptureError::Failed));
                mic_wake();
                return;
            };
            #[allow(deprecated)]
            let Ok(processor) = ctx.create_script_processor_with_buffer_size_and_number_of_input_channels_and_number_of_output_channels(2048, 1, 1) else {
                send_event(&mic_tx, LiveAudioEvent::Error(CaptureError::Failed));
                mic_wake();
                return;
            };
            let src_rate = ctx.sample_rate();
            let proc_closed = mic_closed.clone();
            let proc_muted = mic_muted.clone();
            let proc_level = mic_level.clone();
            let proc_tx = mic_tx.clone();
            let proc_wake = mic_wake.clone();
            let onprocess = Closure::wrap(Box::new(move |ev: AudioProcessingEvent| {
                if *proc_closed.borrow() {
                    return;
                }
                let Ok(buf) = ev.input_buffer() else { return };
                let Ok(channel) = buf.get_channel_data(0) else {
                    return;
                };
                if proc_muted.load(Ordering::Acquire) {
                    proc_level.store(0.0f32.to_bits(), Ordering::Relaxed);
                    if send_silence_when_muted {
                        let out_len = ((channel.len() as f32)
                            / (src_rate / input_rate as f32).max(0.1))
                        .floor() as usize;
                        if out_len > 0 {
                            let _ = proc_tx.try_send(LiveAudioEvent::InputPcm {
                                pcm_base64: zero_pcm_base64(out_len * 2),
                                rms: 0.0,
                            });
                            proc_wake();
                        }
                    }
                    return;
                }
                let pcm = downsample_f32_to_pcm16(&channel, src_rate, input_rate);
                if pcm.is_empty() {
                    return;
                }
                let rms = pcm16_rms(&pcm);
                proc_level.store(rms.to_bits(), Ordering::Relaxed);
                let _ = proc_tx.try_send(LiveAudioEvent::InputPcm {
                    pcm_base64: STANDARD.encode(&pcm),
                    rms,
                });
                proc_wake();
            }) as Box<dyn FnMut(AudioProcessingEvent)>);
            processor.set_onaudioprocess(Some(onprocess.as_ref().unchecked_ref()));
            let _ = source.connect_with_audio_node(&processor);
            if let Ok(gain) = ctx.create_gain() {
                gain.gain().set_value(0.0);
                let _ = processor.connect_with_audio_node(&gain);
                let _ = gain.connect_with_audio_node(&ctx.destination());
            }
            let mut st = mic_state.borrow_mut();
            st.stream = Some(stream);
            st.source = Some(source);
            st.processor = Some(processor);
            st._onprocess = Some(onprocess);
        });

        let out_state = state.clone();
        let out_closed = closed.clone();
        let out_tx = event_tx.clone();
        let out_wake = wake.clone();
        let out_played = played_bytes.clone();
        let out_level = output_level.clone();
        let out_gen = flush_generation.clone();
        wasm_bindgen_futures::spawn_local(async move {
            while let Ok(cmd) = output_rx.recv().await {
                if *out_closed.borrow() {
                    break;
                }
                match cmd {
                    LiveOutputCommand::Chunk { generation, bytes } => {
                        if generation != out_gen.load(Ordering::Acquire) {
                            continue;
                        }
                        let samples = bytes.len() / 2;
                        if samples == 0 {
                            continue;
                        }
                        let mut st = out_state.borrow_mut();
                        let Some(ctx) = st.ctx.clone() else { break };
                        let _ = ctx.resume();
                        let Ok(buf) = ctx.create_buffer(1, samples as u32, output_rate as f32)
                        else {
                            continue;
                        };
                        let floats: Vec<f32> = bytes
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|p| i16::from_le_bytes([p[0], p[1]]) as f32 / 32768.0)
                            .collect();
                        if buf.copy_to_channel(&floats, 0).is_err() {
                            continue;
                        }
                        let Ok(node) = ctx.create_buffer_source() else {
                            continue;
                        };
                        node.set_buffer(Some(&buf));
                        let _ = node.connect_with_audio_node(&ctx.destination());
                        let now = ctx.current_time();
                        let start_at = st.next_start_time.max(now + 0.01);
                        let duration = samples as f64 / f64::from(output_rate);
                        let end_at = start_at + duration;
                        st.next_start_time = end_at;
                        st.next_source_id = st.next_source_id.wrapping_add(1);
                        let source_id = st.next_source_id;
                        let byte_len = (samples * 2) as u64;

                        let ended_state = out_state.clone();
                        let ended_closed = out_closed.clone();
                        let ended_tx = out_tx.clone();
                        let ended_wake = out_wake.clone();
                        let ended_played = out_played.clone();
                        let ended_level = out_level.clone();
                        let onended = Closure::wrap(Box::new(move |_ev: web_sys::Event| {
                            if *ended_closed.borrow() {
                                return;
                            }
                            let became_empty = {
                                let Ok(mut st) = ended_state.try_borrow_mut() else {
                                    return;
                                };
                                if let Some(pos) =
                                    st.active_sources.iter().position(|s| s.id == source_id)
                                {
                                    let entry = st.active_sources.remove(pos);
                                    let _ = entry.node.disconnect();
                                    ended_played.fetch_add(entry.byte_len, Ordering::AcqRel);
                                    st.active_sources.is_empty()
                                } else {
                                    false
                                }
                            };
                            if became_empty {
                                ended_level.store(0.0f32.to_bits(), Ordering::Relaxed);
                                let _ = ended_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                                ended_wake();
                            }
                        })
                            as Box<dyn FnMut(web_sys::Event)>);
                        #[allow(deprecated)]
                        node.set_onended(Some(onended.as_ref().unchecked_ref()));

                        let was_empty = st.active_sources.is_empty();
                        let _ = node.start_with_when(start_at);
                        st.active_sources.push(ScheduledSource {
                            id: source_id,
                            node,
                            start_time: start_at,
                            end_time: end_at,
                            byte_len,
                            _onended: onended,
                        });
                        if was_empty {
                            let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(true));
                            out_wake();
                        }
                    }
                    LiveOutputCommand::Flush => {
                        if out_state.borrow_mut().flush_sources(&out_played) {
                            let _ = out_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                            out_wake();
                        }
                    }
                    LiveOutputCommand::Close => break,
                }
            }
            out_state.borrow_mut().cleanup(&out_played);
        });

        let flush_state = state.clone();
        let flush_played = played_bytes.clone();
        let flush_tx = event_tx;
        let flush_wake = wake;
        let close_played = played_bytes.clone();
        Ok(LiveAudioHandle {
            events: event_rx,
            muted,
            input_level,
            output_level,
            played_bytes,
            flush_generation,
            output_tx,
            flush_hook: Some(Box::new(move || {
                if let Ok(mut st) = flush_state.try_borrow_mut() {
                    if st.flush_sources(&flush_played) {
                        let _ = flush_tx.try_send(LiveAudioEvent::PlaybackChanged(false));
                        flush_wake();
                    }
                }
            })),
            close_fn: Some(Box::new(move || {
                *closed.borrow_mut() = true;
                state.borrow_mut().cleanup(&close_played);
            })),
        })
    }
}
