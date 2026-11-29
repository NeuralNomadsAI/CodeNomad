//! Cross-platform microphone capture (Windows `winmm`, Web `MediaRecorder`, Unix native tools).
//! Never simulates recording when hardware or permissions are absent.
use codenomad_client::{Receiver, Wake};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedAudio {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub filename: String,
    pub canonical_wav: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureError {
    Unavailable,
    PermissionDenied,
    Empty,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureEvent {
    Started,
    Finished(Result<RecordedAudio, CaptureError>),
}

pub struct CaptureHandle {
    pub events: Receiver<CaptureEvent>,
    stop_fn: Option<Box<dyn FnOnce(bool)>>,
}

impl CaptureHandle {
    pub fn finish(&mut self) {
        if let Some(stop) = self.stop_fn.take() {
            stop(true);
        }
    }

    pub fn cancel(&mut self) {
        if let Some(stop) = self.stop_fn.take() {
            stop(false);
        }
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod test_override {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    pub(super) struct MockCapture {
        pub available: bool,
        pub next_result: Option<Result<RecordedAudio, CaptureError>>,
    }

    static SERIALIZE: Mutex<()> = Mutex::new(());
    pub(super) static MOCK: Mutex<Option<MockCapture>> = Mutex::new(None);

    pub(crate) struct CaptureMockGuard {
        _lock: MutexGuard<'static, ()>,
    }

    impl Drop for CaptureMockGuard {
        fn drop(&mut self) {
            *MOCK.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    pub(crate) fn mock_capture(
        available: bool,
        next_result: Option<Result<RecordedAudio, CaptureError>>,
    ) -> CaptureMockGuard {
        let lock = SERIALIZE.lock().unwrap_or_else(|e| e.into_inner());
        *MOCK.lock().unwrap_or_else(|e| e.into_inner()) = Some(MockCapture {
            available,
            next_result,
        });
        CaptureMockGuard { _lock: lock }
    }
}

#[cfg(test)]
pub(crate) use test_override::mock_capture;

pub fn microphone_available() -> bool {
    #[cfg(test)]
    {
        return test_override::MOCK
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|m| m.available);
    }
    #[cfg(not(test))]
    platform_microphone_available()
}

/// Maximum raw 16 kHz mono S16LE PCM payload accepted by local Hex (120 s).
pub const HEX_MAX_PCM_BYTES: usize = 120 * 16_000 * 2;
/// Maximum raw mono S16LE PCM payload that fits inside `POST /api/speech/transcribe`'s
/// 1 MiB JSON+base64 envelope (leaving 4 KiB headroom for JSON fields; ≈49 s at 8 kHz).
pub const API_MAX_PCM_BYTES: usize =
    (((codenomad_client::speech::MAX_TRANSCRIPTION_BODY_BYTES - 4096) / 4) * 3 - 44) & !1;
pub const HEX_PCM_RATE: u32 = 16_000;
pub const API_PCM_RATE: u32 = 8_000;

pub fn start_capture(
    sample_rate: u32,
    max_audio_bytes: usize,
    wake: Wake,
) -> Result<CaptureHandle, CaptureError> {
    #[cfg(test)]
    {
        let _ = (sample_rate, max_audio_bytes);
        let mock = test_override::MOCK
            .lock()
            .unwrap()
            .as_mut()
            .map(|m| (m.available, m.next_result.take()));
        let Some((available, result)) = mock else {
            return Err(CaptureError::Unavailable);
        };
        if !available {
            return Err(CaptureError::Unavailable);
        }
        let (tx, rx) = codenomad_client::bounded(2);
        let _ = tx.try_send(CaptureEvent::Started);
        wake();
        let result = result.unwrap_or(Err(CaptureError::Empty));
        Ok(CaptureHandle {
            events: rx,
            stop_fn: Some(Box::new(move |finish| {
                if finish {
                    let _ = tx.try_send(CaptureEvent::Finished(result));
                    wake();
                }
            })),
        })
    }
    #[cfg(not(test))]
    platform_start_capture(sample_rate, max_audio_bytes, wake)
}

#[cfg(all(target_os = "windows", not(test)))]
fn platform_microphone_available() -> bool {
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
    let available = codenomad_host_process::audio::input_available();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), available));
    }
    available
}

#[cfg(all(target_os = "windows", not(test)))]
fn platform_start_capture(
    sample_rate: u32,
    max_audio_bytes: usize,
    wake: Wake,
) -> Result<CaptureHandle, CaptureError> {
    use codenomad_host_process::audio::{RecordControl, RecordError, record_pcm16_mono};
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    };

    if !platform_microphone_available() {
        return Err(CaptureError::Unavailable);
    }
    const RECORD: u8 = 0;
    const FINISH: u8 = 1;
    const CANCEL: u8 = 2;

    let state = Arc::new(AtomicU8::new(RECORD));
    let worker_state = state.clone();
    let (tx, rx) = codenomad_client::bounded(4);
    let wake_start = wake.clone();
    let wake_done = wake;
    let tx_start = tx.clone();

    std::thread::Builder::new()
        .name("rune-mic-capture".into())
        .spawn(move || {
            let outcome = record_pcm16_mono(
                sample_rate,
                max_audio_bytes,
                || {
                    if super::is_shutting_down() {
                        return RecordControl::Cancel;
                    }
                    match worker_state.load(Ordering::Acquire) {
                        FINISH => RecordControl::Finish,
                        CANCEL => RecordControl::Cancel,
                        _ => RecordControl::Record,
                    }
                },
                || {
                    let _ = tx_start.try_send(CaptureEvent::Started);
                    wake_start();
                },
            );
            if worker_state.load(Ordering::Acquire) == CANCEL {
                return;
            }
            let event = match outcome {
                Ok((pcm, actual_rate)) => {
                    match super::wav::encode_mono_s16le_wav_at(&pcm, actual_rate) {
                        Some(wav) => CaptureEvent::Finished(Ok(RecordedAudio {
                            bytes: wav,
                            mime_type: "audio/wav".into(),
                            filename: "prompt-input.wav".into(),
                            canonical_wav: actual_rate == super::wav::PCM_RATE,
                        })),
                        None => CaptureEvent::Finished(Err(CaptureError::Empty)),
                    }
                }
                Err(RecordError::Cancelled) => return,
                Err(RecordError::Empty) => CaptureEvent::Finished(Err(CaptureError::Empty)),
                Err(RecordError::Failed) => CaptureEvent::Finished(Err(CaptureError::Failed)),
            };
            let _ = tx.try_send(event);
            wake_done();
        })
        .map_err(|_| CaptureError::Failed)?;

    Ok(CaptureHandle {
        events: rx,
        stop_fn: Some(Box::new(move |finish| {
            state.store(if finish { FINISH } else { CANCEL }, Ordering::Release);
        })),
    })
}

#[cfg(all(unix, not(target_arch = "wasm32"), not(test)))]
fn unix_capture_command(sample_rate: u32) -> Option<(&'static str, &'static [&'static str], u32)> {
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
    let use_8k = sample_rate == API_PCM_RATE;
    let actual_rate = if use_8k { API_PCM_RATE } else { HEX_PCM_RATE };
    #[cfg(target_os = "macos")]
    {
        if has_binary("rec") {
            let args: &'static [&'static str] = if use_8k {
                &[
                    "-q",
                    "-t",
                    "raw",
                    "-b",
                    "16",
                    "-e",
                    "signed-integer",
                    "-c",
                    "1",
                    "-r",
                    "8000",
                    "-",
                ]
            } else {
                &[
                    "-q",
                    "-t",
                    "raw",
                    "-b",
                    "16",
                    "-e",
                    "signed-integer",
                    "-c",
                    "1",
                    "-r",
                    "16000",
                    "-",
                ]
            };
            return Some(("rec", args, actual_rate));
        }
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        if has_binary("parec") {
            let args: &'static [&'static str] = if use_8k {
                &["--format=s16le", "--rate=8000", "--channels=1", "--raw"]
            } else {
                &["--format=s16le", "--rate=16000", "--channels=1", "--raw"]
            };
            return Some(("parec", args, actual_rate));
        }
        if has_binary("pw-record") {
            let args: &'static [&'static str] = if use_8k {
                &["--format", "s16", "--rate", "8000", "--channels", "1", "-"]
            } else {
                &["--format", "s16", "--rate", "16000", "--channels", "1", "-"]
            };
            return Some(("pw-record", args, actual_rate));
        }
        if has_binary("arecord") {
            let args: &'static [&'static str] = if use_8k {
                &[
                    "-q", "-f", "S16_LE", "-r", "8000", "-c", "1", "-t", "raw", "-",
                ]
            } else {
                &[
                    "-q", "-f", "S16_LE", "-r", "16000", "-c", "1", "-t", "raw", "-",
                ]
            };
            return Some(("arecord", args, actual_rate));
        }
        None
    }
}

#[cfg(all(unix, not(target_arch = "wasm32"), not(test)))]
fn platform_microphone_available() -> bool {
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
    let available = unix_capture_command(HEX_PCM_RATE).is_some();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), available));
    }
    available
}

#[cfg(all(unix, not(target_arch = "wasm32"), not(test)))]
fn platform_start_capture(
    sample_rate: u32,
    max_audio_bytes: usize,
    wake: Wake,
) -> Result<CaptureHandle, CaptureError> {
    use std::{
        io::Read,
        process::{Command, Stdio},
        sync::{
            Arc,
            atomic::{AtomicU8, Ordering},
        },
    };

    let Some((program, args, actual_rate)) = unix_capture_command(sample_rate) else {
        return Err(CaptureError::Unavailable);
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| CaptureError::Unavailable)?;

    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(CaptureError::Failed);
    };
    let child = Arc::new(std::sync::Mutex::new(Some(child)));
    let child_stop = child.clone();
    let mode = Arc::new(AtomicU8::new(0)); // 0=record, 1=finish, 2=cancel
    let mode_stop = mode.clone();
    let (tx, rx) = codenomad_client::bounded(4);
    let wake_done = wake.clone();

    let _ = tx.try_send(CaptureEvent::Started);
    wake();

    std::thread::Builder::new()
        .name("rune-unix-mic".into())
        .spawn(move || {
            let max_pcm = max_audio_bytes.clamp(2, super::wav::MAX_WAV_BYTES - 44) & !1;
            let mut pcm = Vec::with_capacity(max_pcm.min(actual_rate as usize * 2 * 10));
            let mut buf = [0u8; 4096];
            let mut read_failed = false;
            loop {
                if super::is_shutting_down() {
                    mode.store(2, Ordering::Release);
                    break;
                }
                match stdout.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let take = n.min(max_pcm.saturating_sub(pcm.len()));
                        pcm.extend_from_slice(&buf[..take]);
                        if pcm.len() >= max_pcm {
                            break;
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        read_failed = true;
                        break;
                    }
                }
            }
            let mut child_failed = false;
            if let Some(mut c) = child.lock().unwrap().take() {
                if mode.load(Ordering::Acquire) == 0 && pcm.len() < max_pcm {
                    child_failed = c.wait().map(|s| !s.success()).unwrap_or(true);
                } else {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            if mode.load(Ordering::Acquire) == 2 {
                return;
            }
            let event = if pcm.is_empty() && (read_failed || child_failed) {
                CaptureEvent::Finished(Err(CaptureError::Failed))
            } else {
                match super::wav::encode_mono_s16le_wav_at(&pcm, actual_rate) {
                    Some(wav) => CaptureEvent::Finished(Ok(RecordedAudio {
                        bytes: wav,
                        mime_type: "audio/wav".into(),
                        filename: "prompt-input.wav".into(),
                        canonical_wav: actual_rate == super::wav::PCM_RATE,
                    })),
                    None => CaptureEvent::Finished(Err(CaptureError::Empty)),
                }
            };
            let _ = tx.try_send(event);
            wake_done();
        })
        .map_err(|_| CaptureError::Failed)?;

    Ok(CaptureHandle {
        events: rx,
        stop_fn: Some(Box::new(move |finish| {
            mode_stop.store(if finish { 1 } else { 2 }, Ordering::Release);
            if let Some(mut c) = child_stop.lock().unwrap().take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        })),
    })
}

#[cfg(target_arch = "wasm32")]
fn platform_microphone_available() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    if !window.is_secure_context() {
        return false;
    }
    let has_media_devices = window.navigator().media_devices().is_ok();
    let has_recorder =
        js_sys::Reflect::has(&window, &wasm_bindgen::JsValue::from_str("MediaRecorder"))
            .unwrap_or(false);
    has_media_devices && has_recorder
}

#[cfg(target_arch = "wasm32")]
fn platform_start_capture(
    _sample_rate: u32,
    max_audio_bytes: usize,
    wake: Wake,
) -> Result<CaptureHandle, CaptureError> {
    use std::{cell::RefCell, rc::Rc};
    use wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{
        Blob, BlobEvent, BlobPropertyBag, MediaRecorder, MediaRecorderOptions, MediaStream,
        MediaStreamConstraints, MediaStreamTrack,
    };

    const WEB_AUDIO_BITS_PER_SECOND: u32 = 32_000;
    const WEB_MAX_CHUNKS_120S: usize = 480; // 480 * 250 ms = 120 s safety ceiling

    if !platform_microphone_available() {
        return Err(CaptureError::Unavailable);
    }

    let web_byte_budget = max_audio_bytes.clamp(64 * 1024, API_MAX_PCM_BYTES);

    struct WebRecorderState {
        recorder: Option<MediaRecorder>,
        stream: Option<MediaStream>,
        chunks: Vec<Blob>,
        accumulated_bytes: usize,
        mime_type: String,
        cancelled: bool,
        finish_requested: bool,
        _on_data: Option<Closure<dyn FnMut(BlobEvent)>>,
        _on_stop: Option<Closure<dyn FnMut()>>,
        _on_error: Option<Closure<dyn FnMut()>>,
    }

    fn stop_tracks(stream: &Option<MediaStream>) {
        if let Some(s) = stream {
            let tracks = s.get_tracks();
            for i in 0..tracks.length() {
                if let Ok(track) = tracks.get(i).dyn_into::<MediaStreamTrack>() {
                    track.stop();
                }
            }
        }
    }

    let state = Rc::new(RefCell::new(WebRecorderState {
        recorder: None,
        stream: None,
        chunks: Vec::new(),
        accumulated_bytes: 0,
        mime_type: "audio/webm".into(),
        cancelled: false,
        finish_requested: false,
        _on_data: None,
        _on_stop: None,
        _on_error: None,
    }));
    let (tx, rx) = codenomad_client::bounded(4);
    let state_task = state.clone();
    let wake_task = wake.clone();

    wasm_bindgen_futures::spawn_local(async move {
        let Some(window) = web_sys::window() else {
            let _ = tx.try_send(CaptureEvent::Finished(Err(CaptureError::Unavailable)));
            wake_task();
            return;
        };
        let Ok(devices) = window.navigator().media_devices() else {
            let _ = tx.try_send(CaptureEvent::Finished(Err(CaptureError::Unavailable)));
            wake_task();
            return;
        };
        let constraints = MediaStreamConstraints::new();
        constraints.set_audio(&JsValue::TRUE);
        let Ok(promise) = devices.get_user_media_with_constraints(&constraints) else {
            let _ = tx.try_send(CaptureEvent::Finished(Err(CaptureError::Unavailable)));
            wake_task();
            return;
        };
        let stream_val = match JsFuture::from(promise).await {
            Ok(v) => v,
            Err(err) => {
                let name = js_sys::Reflect::get(&err, &JsValue::from_str("name"))
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_default();
                let kind = if name == "NotAllowedError" || name == "PermissionDeniedError" {
                    CaptureError::PermissionDenied
                } else {
                    CaptureError::Unavailable
                };
                if !state_task.borrow().cancelled {
                    let _ = tx.try_send(CaptureEvent::Finished(Err(kind)));
                    wake_task();
                }
                return;
            }
        };
        let Ok(stream) = stream_val.dyn_into::<MediaStream>() else {
            let _ = tx.try_send(CaptureEvent::Finished(Err(CaptureError::Failed)));
            wake_task();
            return;
        };
        if state_task.borrow().cancelled {
            stop_tracks(&Some(stream));
            return;
        }

        let preferred = ["audio/webm;codecs=opus", "audio/webm", "audio/mp4"]
            .into_iter()
            .find(|m| MediaRecorder::is_type_supported(m));
        let recorder = {
            let opts = MediaRecorderOptions::new();
            if let Some(mime) = preferred {
                opts.set_mime_type(mime);
            }
            opts.set_audio_bits_per_second(WEB_AUDIO_BITS_PER_SECOND);
            MediaRecorder::new_with_media_stream_and_media_recorder_options(&stream, &opts)
                .or_else(|_| MediaRecorder::new_with_media_stream(&stream))
        };
        let Ok(recorder) = recorder else {
            stop_tracks(&Some(stream));
            let _ = tx.try_send(CaptureEvent::Finished(Err(CaptureError::Unavailable)));
            wake_task();
            return;
        };

        let mime = preferred
            .map(str::to_owned)
            .or_else(|| {
                let m = recorder.mime_type();
                (!m.is_empty()).then_some(m)
            })
            .unwrap_or_else(|| "audio/webm".into());

        let state_data = state_task.clone();
        let on_data = Closure::<dyn FnMut(BlobEvent)>::new(move |ev: BlobEvent| {
            if let Some(blob) = ev.data() {
                let chunk_bytes = js_sys::Reflect::get(&blob, &JsValue::from_str("size"))
                    .ok()
                    .and_then(|v| v.as_f64())
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .map_or(0usize, |n| n as usize);
                let stop_now = {
                    let mut st = state_data.borrow_mut();
                    let next_total = st.accumulated_bytes.saturating_add(chunk_bytes);
                    if next_total <= web_byte_budget || st.chunks.is_empty() {
                        st.accumulated_bytes = next_total;
                        st.chunks.push(blob);
                    }
                    let over_budget =
                        next_total >= web_byte_budget || st.chunks.len() >= WEB_MAX_CHUNKS_120S;
                    if over_budget && !st.finish_requested && !st.cancelled {
                        st.finish_requested = true;
                        st.recorder.clone()
                    } else {
                        None
                    }
                };
                if let Some(rec) = stop_now {
                    let _ = rec.stop();
                }
            }
        });
        recorder.set_ondataavailable(Some(on_data.as_ref().unchecked_ref()));

        let cleanup_recorder = |st: &mut WebRecorderState| {
            if let Some(rec) = st.recorder.take() {
                rec.set_ondataavailable(None);
                rec.set_onstop(None);
                rec.set_onerror(None);
            }
            stop_tracks(&st.stream);
            st.stream = None;
            let closures = (st._on_data.take(), st._on_stop.take(), st._on_error.take());
            if closures.0.is_some() || closures.1.is_some() || closures.2.is_some() {
                wasm_bindgen_futures::spawn_local(async move {
                    drop(closures);
                });
            }
        };

        let state_stop = state_task.clone();
        let tx_stop = tx.clone();
        let wake_stop = wake_task.clone();
        let on_stop = Closure::<dyn FnMut()>::new(move || {
            let (cancelled, chunks, mime_type) = {
                let mut st = state_stop.borrow_mut();
                cleanup_recorder(&mut st);
                let chunks = std::mem::take(&mut st.chunks);
                (st.cancelled, chunks, st.mime_type.clone())
            };
            if cancelled {
                return;
            }
            if chunks.is_empty() {
                let _ = tx_stop.try_send(CaptureEvent::Finished(Err(CaptureError::Empty)));
                wake_stop();
                return;
            }
            let parts = js_sys::Array::new();
            for chunk in chunks {
                parts.push(&chunk);
            }
            let bag = BlobPropertyBag::new();
            bag.set_type(&mime_type);
            let Ok(blob) = Blob::new_with_blob_sequence_and_options(&parts, &bag) else {
                let _ = tx_stop.try_send(CaptureEvent::Finished(Err(CaptureError::Failed)));
                wake_stop();
                return;
            };
            let tx_buf = tx_stop.clone();
            let wake_buf = wake_stop.clone();
            let ext = if mime_type.contains("mp4") {
                "m4a"
            } else {
                "webm"
            };
            wasm_bindgen_futures::spawn_local(async move {
                match JsFuture::from(blob.array_buffer()).await {
                    Ok(ab) => {
                        let bytes = js_sys::Uint8Array::new(&ab).to_vec();
                        let res = if bytes.is_empty() {
                            Err(CaptureError::Empty)
                        } else {
                            Ok(RecordedAudio {
                                bytes,
                                mime_type,
                                filename: format!("prompt-input.{ext}"),
                                canonical_wav: false,
                            })
                        };
                        let _ = tx_buf.try_send(CaptureEvent::Finished(res));
                        wake_buf();
                    }
                    Err(_) => {
                        let _ = tx_buf.try_send(CaptureEvent::Finished(Err(CaptureError::Failed)));
                        wake_buf();
                    }
                }
            });
        });
        recorder.set_onstop(Some(on_stop.as_ref().unchecked_ref()));

        let state_err = state_task.clone();
        let tx_err = tx.clone();
        let wake_err = wake_task.clone();
        let on_error = Closure::<dyn FnMut()>::new(move || {
            let mut st = state_err.borrow_mut();
            let was_cancelled = st.cancelled;
            cleanup_recorder(&mut st);
            if !was_cancelled {
                let _ = tx_err.try_send(CaptureEvent::Finished(Err(CaptureError::Failed)));
                wake_err();
            }
        });
        recorder.set_onerror(Some(on_error.as_ref().unchecked_ref()));

        if recorder.start_with_time_slice(250).is_err() {
            recorder.set_ondataavailable(None);
            recorder.set_onstop(None);
            recorder.set_onerror(None);
            stop_tracks(&Some(stream));
            let _ = tx.try_send(CaptureEvent::Finished(Err(CaptureError::Failed)));
            wake_task();
            return;
        }

        let finish_now = {
            let mut st = state_task.borrow_mut();
            st.mime_type = mime;
            st.stream = Some(stream);
            st.recorder = Some(recorder.clone());
            st._on_data = Some(on_data);
            st._on_stop = Some(on_stop);
            st._on_error = Some(on_error);
            st.finish_requested
        };
        let _ = tx.try_send(CaptureEvent::Started);
        wake_task();
        if finish_now {
            let _ = recorder.stop();
        }
    });

    Ok(CaptureHandle {
        events: rx,
        stop_fn: Some(Box::new(move |finish| {
            let mut st = state.borrow_mut();
            if finish {
                st.finish_requested = true;
                if let Some(rec) = &st.recorder {
                    let _ = rec.stop();
                }
            } else {
                st.cancelled = true;
                if let Some(rec) = st.recorder.take() {
                    rec.set_ondataavailable(None);
                    rec.set_onstop(None);
                    rec.set_onerror(None);
                    let _ = rec.stop();
                }
                stop_tracks(&st.stream);
                st.stream = None;
                let closures = (st._on_data.take(), st._on_stop.take(), st._on_error.take());
                if closures.0.is_some() || closures.1.is_some() || closures.2.is_some() {
                    wasm_bindgen_futures::spawn_local(async move {
                        drop(closures);
                    });
                }
            }
        })),
    })
}
