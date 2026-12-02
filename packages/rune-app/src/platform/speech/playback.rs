//! Cross-platform TTS audio playback (Windows `waveOut` + MCI, Web `HtmlAudioElement`, Unix native players).
use codenomad_client::{Receiver, Wake};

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

pub fn play_audio(bytes: Vec<u8>, mime_type: String, wake: Wake) -> Result<PlaybackHandle, ()> {
    #[cfg(test)]
    if let Some(available) = *test_override::MOCK_AVAILABLE.lock().unwrap() {
        if !available {
            return Err(());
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
    platform_play_audio(bytes, mime_type, wake)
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

#[cfg(all(unix, not(target_os = "android")))]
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

#[cfg(all(unix, not(target_os = "android")))]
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

#[cfg(all(unix, not(target_os = "android")))]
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
fn platform_playback_available() -> bool {
    false
}

#[cfg(target_os = "android")]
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
    use std::{cell::RefCell, rc::Rc};
    use wasm_bindgen::{JsCast, closure::Closure};
    use web_sys::{Blob, BlobPropertyBag, HtmlAudioElement, Url};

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
    let audio = HtmlAudioElement::new_with_src(&url).map_err(|_| {
        let _ = Url::revoke_object_url(&url);
    })?;

    struct WebAudioState {
        audio: Option<HtmlAudioElement>,
        url: Option<String>,
        _on_ended: Option<Closure<dyn FnMut()>>,
        _on_error: Option<Closure<dyn FnMut()>>,
    }

    impl WebAudioState {
        fn cleanup(&mut self) {
            if let Some(a) = self.audio.take() {
                a.set_onended(None);
                a.set_onerror(None);
                let _ = a.pause();
                let _ = a.remove_attribute("src");
                a.load();
            }
            if let Some(u) = self.url.take() {
                let _ = Url::revoke_object_url(&u);
            }
            let closures = (self._on_ended.take(), self._on_error.take());
            if closures.0.is_some() || closures.1.is_some() {
                wasm_bindgen_futures::spawn_local(async move {
                    drop(closures);
                });
            }
        }
    }

    let state = Rc::new(RefCell::new(WebAudioState {
        audio: Some(audio.clone()),
        url: Some(url),
        _on_ended: None,
        _on_error: None,
    }));
    let (tx, rx) = codenomad_client::bounded(1);

    let st_end = state.clone();
    let tx_end = tx.clone();
    let wake_end = wake.clone();
    let on_ended = Closure::<dyn FnMut()>::new(move || {
        st_end.borrow_mut().cleanup();
        let _ = tx_end.try_send(PlaybackOutcome::Finished);
        wake_end();
    });
    audio.set_onended(Some(on_ended.as_ref().unchecked_ref()));

    let st_err = state.clone();
    let tx_err = tx.clone();
    let wake_err = wake.clone();
    let on_error = Closure::<dyn FnMut()>::new(move || {
        st_err.borrow_mut().cleanup();
        let _ = tx_err.try_send(PlaybackOutcome::Failed);
        wake_err();
    });
    audio.set_onerror(Some(on_error.as_ref().unchecked_ref()));

    {
        let mut st = state.borrow_mut();
        st._on_ended = Some(on_ended);
        st._on_error = Some(on_error);
    }

    if let Ok(promise) = audio.play() {
        let st_rej = state.clone();
        wasm_bindgen_futures::spawn_local(async move {
            if wasm_bindgen_futures::JsFuture::from(promise).await.is_err() {
                st_rej.borrow_mut().cleanup();
                let _ = tx.try_send(PlaybackOutcome::Failed);
                wake();
            }
        });
    } else {
        state.borrow_mut().cleanup();
        return Err(());
    }

    Ok(PlaybackHandle {
        done: rx,
        stop_fn: Some(Box::new(move || {
            state.borrow_mut().cleanup();
        })),
    })
}
