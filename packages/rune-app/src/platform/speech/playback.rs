//! Cross-platform TTS audio playback (Windows `waveOut` + MCI, Web `HtmlAudioElement`, Android
//! `AudioTrack`, Unix native players).
#[cfg(target_arch = "wasm32")]
mod web;

use codenomad_client::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    settings::speech::{SpeechPlaybackMode, SpeechTtsFormat},
    speech::{SpeechApiError, SynthesizeSpeechRequest, SynthesizedAudio, synthesize_stream},
};

pub(crate) enum Audio {
    Buffered(SynthesizedAudio),
    #[cfg(target_arch = "wasm32")]
    Streaming(web::Source, codenomad_client::speech::SpeechStream),
}

pub(crate) type Replies = Receiver<Result<Audio, SpeechApiError>>;

pub(crate) fn synthesize(
    backend: Backend,
    text: String,
    format: SpeechTtsFormat,
    mode: SpeechPlaybackMode,
    wake: Wake,
) -> (Sender<()>, Replies) {
    // Native players require WAV on Unix, Android included, and WAV or MP3 on Windows.
    let format = if cfg!(all(unix, not(target_arch = "wasm32")))
        || cfg!(target_os = "windows")
            && matches!(format, SpeechTtsFormat::Opus | SpeechTtsFormat::Aac)
    {
        SpeechTtsFormat::Wav
    } else {
        format
    };
    let (cancel, cancelled) = bounded(1);
    let (tx, replies) = bounded(1);
    crate::platform::spawn(async move {
        let prepare = async move {
            let request = SynthesizeSpeechRequest {
                text,
                format: Some(format),
            };
            let stream = synthesize_stream(&backend, request).await?;
            #[cfg(target_arch = "wasm32")]
            if mode == SpeechPlaybackMode::Streaming
                && let Some(source) = web::Source::open(&stream.mime_type).await
            {
                return Ok(Audio::Streaming(source, stream));
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = mode;
            stream.buffered().await.map(Audio::Buffered)
        };
        if let Some(result) = crate::platform::reads::cancellable(&cancelled, prepare).await
            && tx.send(result).await.is_ok()
        {
            wake();
        }
    });
    (cancel, replies)
}

// Constructed on desktop and web; matched cross-platform.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackOutcome {
    Finished,
    Failed,
}

pub struct PlaybackHandle {
    pub done: Receiver<PlaybackOutcome>,
    stop_fn: Option<Box<dyn FnOnce()>>,
}

impl PlaybackHandle {
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop_fn.take() {
            stop();
        }
    }
}

impl Drop for PlaybackHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod test_override {
    use std::sync::{Mutex, MutexGuard};

    static SERIALIZE: Mutex<()> = Mutex::new(());
    pub(super) static MOCK_AVAILABLE: Mutex<Option<bool>> = Mutex::new(None);

    pub(crate) struct PlaybackMockGuard {
        _lock: MutexGuard<'static, ()>,
    }

    impl Drop for PlaybackMockGuard {
        fn drop(&mut self) {
            *MOCK_AVAILABLE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    pub(crate) fn mock_playback(available: bool) -> PlaybackMockGuard {
        let lock = SERIALIZE.lock().unwrap_or_else(|e| e.into_inner());
        *MOCK_AVAILABLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(available);
        PlaybackMockGuard { _lock: lock }
    }
}

#[cfg(test)]
pub(crate) use test_override::mock_playback;

pub fn playback_available() -> bool {
    #[cfg(test)]
    {
        return test_override::MOCK_AVAILABLE
            .lock()
            .unwrap()
            .unwrap_or(false);
    }
    #[cfg(not(test))]
    platform_playback_available()
}

pub(crate) fn play_audio(
    result: Result<Audio, SpeechApiError>,
    wake: Wake,
) -> Result<PlaybackHandle, SpeechApiError> {
    let audio = result?;
    #[cfg(test)]
    if let Some(available) = *test_override::MOCK_AVAILABLE.lock().unwrap() {
        if !available {
            return Err(SpeechApiError::Failed);
        }
        let (tx, rx) = codenomad_client::bounded(1);
        return Ok(PlaybackHandle {
            done: rx,
            stop_fn: Some(Box::new(move || {
                let _ = tx.try_send(PlaybackOutcome::Finished);
                wake();
            })),
        });
    }
    match audio {
        Audio::Buffered(audio) => platform_play_audio(audio.bytes, audio.mime_type, wake),
        #[cfg(target_arch = "wasm32")]
        Audio::Streaming(source, stream) => source.play(stream, wake),
    }
    .map_err(|_| SpeechApiError::Failed)
}

#[cfg(target_os = "windows")]
fn platform_playback_available() -> bool {
    use std::{
        sync::{Mutex, OnceLock},
        time::{Duration, Instant},
    };
    const CACHE_TTL: Duration = Duration::from_secs(5);
    static CACHE: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((at, available)) = *guard
        && at.elapsed() < CACHE_TTL
    {
        return available;
    }
    let available = codenomad_host_process::audio::output_available();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), available));
    }
    available
}

#[cfg(target_os = "windows")]
fn platform_play_audio(
    bytes: Vec<u8>,
    _mime_type: String,
    wake: Wake,
) -> Result<PlaybackHandle, ()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    if bytes.is_empty() || !platform_playback_available() {
        return Err(());
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancelled.clone();
    let (tx, rx) = codenomad_client::bounded(1);

    std::thread::Builder::new()
        .name("rune-tts-playback".into())
        .spawn(move || {
            let is_cancelled =
                || worker_cancel.load(Ordering::Acquire) || super::is_shutting_down();
            let played = if let Some(wav) = super::wav::parse_pcm16_wav(&bytes) {
                codenomad_host_process::audio::play_pcm16(
                    wav.sample_rate,
                    wav.channels,
                    &wav.pcm,
                    is_cancelled,
                )
            } else {
                codenomad_host_process::audio::play_mp3_bytes(&bytes, is_cancelled)
            };
            let outcome = if played.is_ok() {
                PlaybackOutcome::Finished
            } else {
                PlaybackOutcome::Failed
            };
            let _ = tx.try_send(outcome);
            wake();
        })
        .map_err(|_| ())?;

    Ok(PlaybackHandle {
        done: rx,
        stop_fn: Some(Box::new(move || {
            cancelled.store(true, Ordering::Release);
        })),
    })
}

#[cfg(all(unix, not(mobile)))]
fn unix_player_command(
    mime_type: &str,
) -> Option<(&'static str, &'static [&'static str], &'static str)> {
    fn has_binary(name: &str) -> bool {
        use std::os::unix::fs::PermissionsExt;
        let Some(path) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&path).any(|dir| {
            std::fs::metadata(dir.join(name))
                .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        })
    }
    let ext = if mime_type.contains("wav") {
        "wav"
    } else if mime_type.contains("ogg") || mime_type.contains("opus") {
        "ogg"
    } else if mime_type.contains("aac") {
        "aac"
    } else {
        "mp3"
    };
    #[cfg(target_os = "macos")]
    {
        if ext != "ogg" && has_binary("afplay") {
            return Some(("afplay", &[], ext));
        }
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        if has_binary("ffplay") {
            return Some((
                "ffplay",
                &["-nodisp", "-autoexit", "-loglevel", "quiet"],
                ext,
            ));
        }
        if matches!(ext, "wav" | "ogg") && has_binary("pw-play") {
            return Some(("pw-play", &[], ext));
        }
        if matches!(ext, "wav" | "ogg") && has_binary("paplay") {
            return Some(("paplay", &[], ext));
        }
        if ext == "wav" && has_binary("aplay") {
            return Some(("aplay", &["-q"], ext));
        }
        None
    }
}

#[cfg(all(unix, not(mobile)))]
fn platform_playback_available() -> bool {
    use std::{
        sync::{Mutex, OnceLock},
        time::{Duration, Instant},
    };
    const CACHE_TTL: Duration = Duration::from_secs(5);
    static CACHE: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((at, available)) = *guard
        && at.elapsed() < CACHE_TTL
    {
        return available;
    }
    let available = unix_player_command("audio/wav").is_some();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), available));
    }
    available
}

#[cfg(all(unix, not(mobile)))]
fn platform_play_audio(
    bytes: Vec<u8>,
    mime_type: String,
    wake: Wake,
) -> Result<PlaybackHandle, ()> {
    use std::{
        io::Write,
        os::unix::fs::OpenOptionsExt,
        process::{Command, Stdio},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
    };
    static SEQ: AtomicU64 = AtomicU64::new(1);

    if bytes.is_empty() || !platform_playback_available() {
        return Err(());
    }
    let Some((program, args, ext)) = unix_player_command(&mime_type) else {
        return Err(());
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancelled.clone();
    let (tx, rx) = codenomad_client::bounded(1);

    std::thread::Builder::new()
        .name("rune-unix-tts".into())
        .spawn(move || {
            let pid = std::process::id();
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            let mut created = None;
            for _ in 0..8 {
                let id = SEQ.fetch_add(1, Ordering::Relaxed);
                let candidate = std::env::temp_dir()
                    .join(format!("codenomad-rune-tts-{pid}-{nonce:x}-{id}.{ext}"));
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&candidate)
                {
                    Ok(file) => {
                        created = Some((candidate, file));
                        break;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(_) => break,
                }
            }
            let Some((path, mut file)) = created else {
                let _ = tx.try_send(PlaybackOutcome::Failed);
                wake();
                return;
            };
            struct TempFileGuard(std::path::PathBuf);
            impl Drop for TempFileGuard {
                fn drop(&mut self) {
                    let _ = std::fs::remove_file(&self.0);
                }
            }
            let _temp_guard = TempFileGuard(path.clone());
            if worker_cancel.load(Ordering::Acquire) || super::is_shutting_down() {
                let _ = tx.try_send(PlaybackOutcome::Finished);
                wake();
                return;
            }
            if file.write_all(&bytes).is_err() {
                let _ = tx.try_send(PlaybackOutcome::Failed);
                wake();
                return;
            }
            drop(file);

            let Ok(mut child) = Command::new(program)
                .args(args)
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                let _ = tx.try_send(PlaybackOutcome::Failed);
                wake();
                return;
            };

            let ok = loop {
                if worker_cancel.load(Ordering::Acquire) || super::is_shutting_down() {
                    let _ = child.kill();
                    let _ = child.wait();
                    break true;
                }
                match child.try_wait() {
                    Ok(Some(st)) => break st.success(),
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(25)),
                    Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break false;
                    }
                }
            };
            let _ = tx.try_send(if ok {
                PlaybackOutcome::Finished
            } else {
                PlaybackOutcome::Failed
            });
            wake();
        })
        .map_err(|_| ())?;

    Ok(PlaybackHandle {
        done: rx,
        stop_fn: Some(Box::new(move || {
            cancelled.store(true, Ordering::Release);
        })),
    })
}

#[cfg(all(target_os = "android", not(test)))]
use super::android::available as platform_playback_available;

#[cfg(target_os = "android")]
fn platform_play_audio(bytes: Vec<u8>, _: String, wake: Wake) -> Result<PlaybackHandle, ()> {
    use super::live_audio::OutputStreamCmd;
    use std::{
        cell::Cell,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    let wav = super::wav::parse_pcm16_wav(&bytes).ok_or(())?;
    let stopped = Arc::new(AtomicBool::new(false));
    let worker_stopped = stopped.clone();
    let (tx, rx) = bounded(1);
    std::thread::Builder::new()
        .name("rune-tts-playback".into())
        .spawn(move || {
            // The first channel is enough for a voice.
            let frame = usize::from(wav.channels) * 2;
            let pcm = wav.pcm.chunks_exact(frame).flat_map(|f| [f[0], f[1]]);
            let mut pcm = Some(pcm.collect());
            let finished = Cell::new(false);
            let played = super::android::stream_output(
                wav.sample_rate,
                false,
                || {
                    if finished.get()
                        || worker_stopped.load(Ordering::Acquire)
                        || super::is_shutting_down()
                    {
                        return OutputStreamCmd::Close;
                    }
                    pcm.take()
                        .map_or(OutputStreamCmd::Idle, OutputStreamCmd::Chunk)
                },
                |playing| finished.set(!playing),
                |_| {},
            );
            let _ = tx.try_send(match played {
                Ok(()) => PlaybackOutcome::Finished,
                Err(_) => PlaybackOutcome::Failed,
            });
            wake();
        })
        .map_err(|_| ())?;

    Ok(PlaybackHandle {
        done: rx,
        stop_fn: Some(Box::new(move || {
            stopped.store(true, Ordering::Release);
        })),
    })
}

#[cfg(all(target_os = "ios", not(test)))]
fn platform_playback_available() -> bool {
    false
}

#[cfg(target_os = "ios")]
fn platform_play_audio(_: Vec<u8>, _: String, _: Wake) -> Result<PlaybackHandle, ()> {
    Err(())
}

#[cfg(target_arch = "wasm32")]
fn platform_playback_available() -> bool {
    web_sys::window().is_some()
}

#[cfg(target_arch = "wasm32")]
fn platform_play_audio(
    bytes: Vec<u8>,
    mime_type: String,
    wake: Wake,
) -> Result<PlaybackHandle, ()> {
    use web_sys::{Blob, BlobPropertyBag, Url};

    if bytes.is_empty() || !platform_playback_available() {
        return Err(());
    }
    let arr = js_sys::Uint8Array::from(bytes.as_slice());
    let parts = js_sys::Array::new();
    parts.push(&arr.buffer());
    let bag = BlobPropertyBag::new();
    bag.set_type(&mime_type);
    let blob = Blob::new_with_buffer_source_sequence_and_options(&parts, &bag).map_err(|_| ())?;
    let url = Url::create_object_url_with_blob(&blob).map_err(|_| ())?;
    web::Player::new(url)?.play(wake)
}
