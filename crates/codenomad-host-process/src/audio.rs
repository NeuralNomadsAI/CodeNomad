//! Windows waveform audio capture (16 kHz mono 16-bit PCM) and PCM playback via `winmm`
//! (`waveIn*` / `waveOut*`), with zero extra crates, zero console windows, and instant cancel.
#![cfg(windows)]

use std::{
    collections::VecDeque,
    io::Write,
    ptr,
    sync::atomic::{AtomicU64, Ordering, fence},
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Media::{
        Audio::{
            HWAVEIN, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
            waveInAddBuffer, waveInClose, waveInGetNumDevs, waveInOpen, waveInPrepareHeader,
            waveInReset, waveInStart, waveInStop, waveInUnprepareHeader, waveOutClose,
            waveOutGetNumDevs, waveOutOpen, waveOutPrepareHeader, waveOutReset,
            waveOutUnprepareHeader, waveOutWrite,
        },
        MMSYSERR_NOERROR,
        Multimedia::mciSendStringW,
    },
    System::Threading::{CreateEventW, WaitForSingleObject},
};

const CALLBACK_EVENT: u32 = 0x0005_0000;
const PCM_RATE: u32 = 16_000;
const RECORD_LIMIT: Duration = Duration::from_secs(120);
const MAX_PCM_BYTES: usize = RECORD_LIMIT.as_secs() as usize * PCM_RATE as usize * 2;
const BUFFER_COUNT: usize = 4;
const HEADER_SIZE: u32 = std::mem::size_of::<WAVEHDR>() as u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordControl {
    Record,
    Finish,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    Cancelled,
    Empty,
    Failed,
}

struct RawWaveHdr(*mut WAVEHDR);

impl RawWaveHdr {
    fn new(hdr: WAVEHDR) -> Self {
        Self(Box::into_raw(Box::new(hdr)))
    }

    fn as_ptr(&self) -> *mut WAVEHDR {
        self.0
    }

    /// Reads `dwFlags` with volatile semantics and issues an acquire fence once `WHDR_DONE` is set
    /// so subsequent reads of `dwBytesRecorded` and the audio buffer observe the driver's writes.
    unsafe fn is_done(&self) -> bool {
        // SAFETY: `self.0` points to a live heap-allocated `WAVEHDR` owned by `self`.
        let flags = unsafe { ptr::read_volatile(ptr::addr_of!((*self.0).dwFlags)) };
        if (flags & WHDR_DONE) != 0 {
            fence(Ordering::Acquire);
            true
        } else {
            false
        }
    }
}

impl Drop for RawWaveHdr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: callers only drop headers once WinMM has relinquished them.
            unsafe {
                drop(Box::from_raw(self.0));
            }
            self.0 = ptr::null_mut();
        }
    }
}

struct OwnedEvent(HANDLE);

impl OwnedEvent {
    fn new() -> Result<Self, ()> {
        // SAFETY: creating an unnamed auto-reset event with default security attributes.
        let handle = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
        if handle.is_null() {
            Err(())
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: handle was returned by `CreateEventW` and is owned by `self`.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

pub fn input_available() -> bool {
    // SAFETY: `waveInGetNumDevs` takes no pointers and queries audio input count.
    unsafe { waveInGetNumDevs() > 0 }
}

pub fn output_available() -> bool {
    // SAFETY: `waveOutGetNumDevs` takes no pointers and queries audio output count.
    unsafe { waveOutGetNumDevs() > 0 }
}

fn pcm_wave_format(sample_rate: u32, channels: u16) -> WAVEFORMATEX {
    let block_align = channels.saturating_mul(2);
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: channels,
        nSamplesPerSec: sample_rate,
        nAvgBytesPerSec: sample_rate.saturating_mul(u32::from(block_align)),
        nBlockAlign: block_align,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

fn close_input(
    handle: HWAVEIN,
    event: OwnedEvent,
    headers: Vec<RawWaveHdr>,
    buffers: Vec<Box<[u8]>>,
    prepared: usize,
) -> Result<(), ()> {
    // SAFETY: all prepared headers and their backing buffers remain live through close.
    unsafe {
        let _ = waveInStop(handle);
        let reset = waveInReset(handle) == MMSYSERR_NOERROR;
        let mut released = true;
        for hdr in headers.iter().take(prepared) {
            released &=
                waveInUnprepareHeader(handle, hdr.as_ptr(), HEADER_SIZE) == MMSYSERR_NOERROR;
        }
        if waveInClose(handle) != MMSYSERR_NOERROR {
            // A driver refusing both release and close may still write to the buffers.
            if !released {
                std::mem::forget((headers, buffers));
            }
            std::mem::forget(event);
            return Err(());
        }
        if reset && released { Ok(()) } else { Err(()) }
    }
}

/// Records mono signed 16-bit LE PCM at `preferred_rate` Hz (falling back to 16 kHz if the
/// driver rejects `preferred_rate`) until `control()` returns `Finish` or `Cancel`,
/// `max_pcm_bytes` is reached, or the 120 s safety limit elapses.
/// Returns `(pcm_bytes, actual_sample_rate)` with even, non-empty PCM length.
pub fn record_pcm16_mono(
    preferred_rate: u32,
    max_pcm_bytes: usize,
    mut control: impl FnMut() -> RecordControl,
    started: impl FnOnce(),
) -> Result<(Vec<u8>, u32), RecordError> {
    let byte_limit = max_pcm_bytes.clamp(2, MAX_PCM_BYTES) & !1;
    match control() {
        RecordControl::Cancel => return Err(RecordError::Cancelled),
        RecordControl::Finish => return Err(RecordError::Empty),
        RecordControl::Record => {}
    }
    if !input_available() {
        return Err(RecordError::Failed);
    }
    let event = OwnedEvent::new().map_err(|()| RecordError::Failed)?;
    let requested = if preferred_rate == 0 {
        PCM_RATE
    } else {
        preferred_rate
    };
    let mut actual_rate = requested;
    let mut handle: HWAVEIN = ptr::null_mut();
    let mut open_at = |rate: u32| -> bool {
        let format = pcm_wave_format(rate, 1);
        // SAFETY: `format` is valid for the duration of `waveInOpen`; `event.0` stays alive until after `waveInClose`.
        let rc = unsafe {
            waveInOpen(
                &mut handle,
                WAVE_MAPPER,
                &format,
                event.0 as usize,
                0,
                CALLBACK_EVENT,
            )
        };
        rc == MMSYSERR_NOERROR && !handle.is_null()
    };
    if !open_at(requested) {
        if requested == PCM_RATE || !open_at(PCM_RATE) {
            return Err(RecordError::Failed);
        }
        actual_rate = PCM_RATE;
    }

    // 200 ms per rolling buffer (always an even byte count).
    let buffer_bytes = (((actual_rate as usize) * 2) / 5).max(320) & !1;
    let mut buffers: Vec<Box<[u8]>> = (0..BUFFER_COUNT)
        .map(|_| vec![0u8; buffer_bytes].into_boxed_slice())
        .collect();
    let headers: Vec<RawWaveHdr> = buffers
        .iter_mut()
        .map(|buf| {
            RawWaveHdr::new(WAVEHDR {
                lpData: buf.as_mut_ptr().cast(),
                dwBufferLength: buf.len() as u32,
                dwBytesRecorded: 0,
                dwUser: 0,
                dwFlags: 0,
                dwLoops: 0,
                lpNext: ptr::null_mut(),
                reserved: 0,
            })
        })
        .collect();

    let mut prepared = 0usize;
    let mut queued: VecDeque<usize> = VecDeque::with_capacity(BUFFER_COUNT);
    let mut setup_ok = true;
    for (idx, hdr) in headers.iter().enumerate() {
        // SAFETY: `hdr` and its pinned `lpData` buffer stay heap-pinned at stable addresses until unprepare + close.
        let rc = unsafe { waveInPrepareHeader(handle, hdr.as_ptr(), HEADER_SIZE) };
        if rc != MMSYSERR_NOERROR {
            setup_ok = false;
            break;
        }
        prepared += 1;
        // SAFETY: `hdr` was just prepared against `handle`.
        let rc = unsafe { waveInAddBuffer(handle, hdr.as_ptr(), HEADER_SIZE) };
        if rc != MMSYSERR_NOERROR {
            setup_ok = false;
            break;
        }
        queued.push_back(idx);
    }

    let drain_done =
        |headers: &[RawWaveHdr], queued: &mut VecDeque<usize>, pcm: &mut Vec<u8>, requeue: bool| {
            // Drain strictly in FIFO submission order so two buffers completing in the same poll
            // interval are never appended out of chronological order.
            while let Some(&idx) = queued.front() {
                let hdr = &headers[idx];
                // SAFETY: `hdr` is live and `is_done()` uses volatile read + Acquire fence.
                if !unsafe { hdr.is_done() } {
                    break;
                }
                queued.pop_front();
                let raw = hdr.as_ptr();
                // SAFETY: `WHDR_DONE` is set and Acquire fence completed; driver no longer writes this buffer.
                let recorded = unsafe {
                    (ptr::read_volatile(ptr::addr_of!((*raw).dwBytesRecorded)) as usize)
                        .min(buffer_bytes)
                        & !1
                };
                if recorded > 0 && pcm.len() < byte_limit {
                    let take = recorded.min(byte_limit - pcm.len()) & !1;
                    // SAFETY: `lpData` points to our owned `buffer_bytes` slice and `take <= buffer_bytes`.
                    let slice = unsafe {
                        let data = ptr::read_volatile(ptr::addr_of!((*raw).lpData));
                        std::slice::from_raw_parts(data.cast::<u8>(), take)
                    };
                    pcm.extend_from_slice(slice);
                }
                // SAFETY: header is currently owned by us (`WHDR_DONE` set) before optional requeue.
                unsafe {
                    ptr::write_volatile(ptr::addr_of_mut!((*raw).dwBytesRecorded), 0);
                }
                if requeue && pcm.len() < byte_limit {
                    // SAFETY: buffer is no longer in use (`WHDR_DONE` set) and still prepared.
                    let rc = unsafe { waveInAddBuffer(handle, raw, HEADER_SIZE) };
                    if rc != MMSYSERR_NOERROR {
                        return Err(RecordError::Failed);
                    }
                    queued.push_back(idx);
                }
            }
            Ok(())
        };

    let result = if !setup_ok {
        Err(RecordError::Failed)
    } else {
        // SAFETY: `handle` is open and buffers are queued.
        let start_rc = unsafe { waveInStart(handle) };
        if start_rc != MMSYSERR_NOERROR {
            Err(RecordError::Failed)
        } else {
            started();
            let deadline = Instant::now() + RECORD_LIMIT;
            let mut pcm = Vec::with_capacity(byte_limit.min(actual_rate as usize * 2 * 10));
            loop {
                let command = control();
                if command == RecordControl::Cancel {
                    break Err(RecordError::Cancelled);
                }
                let finishing = command == RecordControl::Finish || Instant::now() >= deadline;
                if finishing {
                    // SAFETY: flush in-flight partial samples before the final drain.
                    if unsafe { waveInReset(handle) } != MMSYSERR_NOERROR {
                        break Err(RecordError::Failed);
                    }
                }
                if let Err(err) = drain_done(&headers, &mut queued, &mut pcm, !finishing) {
                    break Err(err);
                }
                if finishing || pcm.len() >= byte_limit {
                    break if pcm.is_empty() {
                        Err(RecordError::Empty)
                    } else {
                        Ok((pcm, actual_rate))
                    };
                }

                // SAFETY: wait briefly for a buffer completion or poll `control()` every 25 ms.
                unsafe {
                    WaitForSingleObject(event.0, 25);
                }
            }
        }
    };

    close_input(handle, event, headers, buffers, prepared).map_err(|()| RecordError::Failed)?;
    result
}

fn close_output(
    handle: HWAVEOUT,
    event: OwnedEvent,
    prepared: impl IntoIterator<Item = (RawWaveHdr, Box<[u8]>)>,
) -> Result<(), ()> {
    // SAFETY: the event and all outstanding buffers are live during reset.
    let reset = unsafe { waveOutReset(handle) } == MMSYSERR_NOERROR;
    let mut result = if reset { Ok(()) } else { Err(()) };
    for (hdr, buf) in prepared {
        // SAFETY: reset or WHDR_DONE returns this buffer to us. A refusal on one
        // header must not prevent releasing the others.
        let released = unsafe {
            (reset || hdr.is_done())
                && waveOutUnprepareHeader(handle, hdr.as_ptr(), HEADER_SIZE) == MMSYSERR_NOERROR
        };
        if !released {
            // WinMM may still reference both allocations.
            std::mem::forget((hdr, buf));
            result = Err(());
        }
    }
    // SAFETY: keep the callback target alive if the device remains open.
    if unsafe { waveOutClose(handle) } != MMSYSERR_NOERROR {
        std::mem::forget(event);
        return Err(());
    }
    result
}

/// Plays signed 16-bit LE PCM synchronously on the default Windows audio output device,
/// stopping immediately if `cancelled()` returns `true`.
pub fn play_pcm16(
    sample_rate: u32,
    channels: u16,
    pcm: &[u8],
    cancelled: impl Fn() -> bool,
) -> Result<(), ()> {
    if pcm.is_empty() || sample_rate == 0 || channels == 0 || channels > 8 || !output_available() {
        return Err(());
    }
    let frame_bytes = usize::from(channels) * 2;
    let aligned_len = (pcm.len() / frame_bytes) * frame_bytes;
    if aligned_len == 0 {
        return Err(());
    }
    if cancelled() {
        return Ok(());
    }

    let event = OwnedEvent::new()?;
    let format = pcm_wave_format(sample_rate, channels);
    let mut handle: HWAVEOUT = ptr::null_mut();
    // SAFETY: `format` is valid for `waveOutOpen`; `event.0` lives until after `waveOutClose`.
    let open_rc = unsafe {
        waveOutOpen(
            &mut handle,
            WAVE_MAPPER,
            &format,
            event.0 as usize,
            0,
            CALLBACK_EVENT,
        )
    };
    if open_rc != MMSYSERR_NOERROR || handle.is_null() {
        return Err(());
    }

    let mut owned = pcm[..aligned_len].to_vec().into_boxed_slice();
    let hdr = RawWaveHdr::new(WAVEHDR {
        lpData: owned.as_mut_ptr().cast(),
        dwBufferLength: owned.len() as u32,
        dwBytesRecorded: 0,
        dwUser: 0,
        dwFlags: 0,
        dwLoops: 0,
        lpNext: ptr::null_mut(),
        reserved: 0,
    });

    // SAFETY: `close_output` keeps the header and data pinned until WinMM releases them.
    let prepared =
        unsafe { waveOutPrepareHeader(handle, hdr.as_ptr(), HEADER_SIZE) } == MMSYSERR_NOERROR;
    // SAFETY: only submit a successfully prepared header.
    let result = if !prepared
        || unsafe { waveOutWrite(handle, hdr.as_ptr(), HEADER_SIZE) } != MMSYSERR_NOERROR
    {
        Err(())
    } else {
        let expected_secs = aligned_len as f64 / (f64::from(sample_rate) * frame_bytes as f64);
        let deadline = Instant::now()
            + Duration::from_secs_f64(expected_secs.max(0.0))
            + Duration::from_secs(10);
        loop {
            // SAFETY: `hdr` remains live until close_output handles completion or cancellation.
            if cancelled() || unsafe { hdr.is_done() } {
                break Ok(());
            }
            if Instant::now() >= deadline {
                break Err(());
            }
            // SAFETY: wait for playback completion or poll cancellation every 25 ms.
            unsafe {
                WaitForSingleObject(event.0, 25);
            }
        }
    };

    close_output(handle, event, prepared.then_some((hdr, owned))).and(result)
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn mci_command(cmd: &str, reply: Option<&mut [u16]>) -> bool {
    let wide = wide_null(cmd);
    let (out_ptr, out_len) = match reply {
        Some(buf) => (buf.as_mut_ptr(), buf.len() as u32),
        None => (ptr::null_mut(), 0),
    };
    // SAFETY: `wide` is NUL-terminated UTF-16; `out_ptr` is either null or valid for `out_len` u16s.
    unsafe { mciSendStringW(wide.as_ptr(), out_ptr, out_len, ptr::null_mut()) == 0 }
}

/// Plays MP3 audio bytes synchronously on the current thread via Windows MCI (`mpegvideo`),
/// polling `cancelled()` every 25 ms and removing the temporary file unconditionally on return.
pub fn play_mp3_bytes(bytes: &[u8], cancelled: impl Fn() -> bool) -> Result<(), ()> {
    static SEQ: AtomicU64 = AtomicU64::new(1);

    if bytes.is_empty() || !output_available() {
        return Err(());
    }
    if cancelled() {
        return Ok(());
    }
    let pid = std::process::id();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let mut created: Option<(u64, std::path::PathBuf, std::fs::File)> = None;
    for _ in 0..8 {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("codenomad-rune-tts-{pid}-{nonce:x}-{id}.mp3"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                created = Some((id, path, file));
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(()),
        }
    }
    let Some((id, path, mut file)) = created else {
        return Err(());
    };
    let alias = format!("cnrune_tts_{pid}_{id}");

    struct TempFileGuard(std::path::PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _temp_guard = TempFileGuard(path.clone());
    file.write_all(bytes).map_err(|_| ())?;
    drop(file);

    let path_str = path.to_string_lossy();
    let open_cmd = format!("open \"{path_str}\" type mpegvideo alias {alias}");
    if !mci_command(&open_cmd, None) {
        return Err(());
    }
    let _ = mci_command(&format!("set {alias} time format milliseconds"), None);
    let mut len_buf = [0u16; 64];
    let fallback_ms = ((bytes.len() as u64) / 4).clamp(60_000, 3_600_000);
    let reported_ms = if mci_command(&format!("status {alias} length"), Some(&mut len_buf)) {
        let len = len_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(len_buf.len());
        String::from_utf16_lossy(&len_buf[..len])
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|&ms| ms > 0)
    } else {
        None
    };
    let max_duration = Duration::from_millis(
        reported_ms
            .unwrap_or(fallback_ms)
            .clamp(10_000, 3_600_000)
            .saturating_add(30_000),
    );
    let result = if mci_command(&format!("play {alias}"), None) {
        let mut status_buf = [0u16; 64];
        let status_cmd = format!("status {alias} mode");
        let start_deadline = Instant::now() + Duration::from_secs(3);
        let max_deadline = Instant::now() + max_duration;
        let mut saw_playing = false;
        let mut failed = false;
        loop {
            if cancelled() {
                break;
            }
            status_buf.fill(0);
            if !mci_command(&status_cmd, Some(&mut status_buf)) {
                failed = !saw_playing;
                break;
            }
            let len = status_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(status_buf.len());
            let mode = String::from_utf16_lossy(&status_buf[..len]);
            if mode.eq_ignore_ascii_case("playing") {
                saw_playing = true;
            } else if mode.eq_ignore_ascii_case("stopped") {
                break;
            } else if !saw_playing && Instant::now() >= start_deadline {
                failed = true;
                break;
            }
            if Instant::now() >= max_deadline {
                failed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if failed { Err(()) } else { Ok(()) }
    } else {
        Err(())
    };

    let _ = mci_command(&format!("stop {alias}"), None);
    let _ = mci_command(&format!("close {alias}"), None);
    result
}

/// Command passed to [`stream_pcm16_mono_output`] for real-time assistant audio playback.
pub enum OutputStreamCmd {
    Chunk(Vec<u8>),
    Flush,
    Idle,
    Close,
}

/// Streams mono signed 16-bit LE PCM from the default Windows microphone at `sample_rate` Hz
/// (16 000 Hz for Gemini Live or 24 000 Hz for OpenAI Realtime) in ~100 ms chunks until
/// `on_chunk` returns `false`.
pub fn stream_pcm16_mono_input(
    sample_rate: u32,
    mut on_chunk: impl FnMut(&[u8]) -> bool,
) -> Result<(), ()> {
    if sample_rate == 0 || !input_available() {
        return Err(());
    }
    let event = OwnedEvent::new()?;
    let format = pcm_wave_format(sample_rate, 1);
    let mut handle: HWAVEIN = ptr::null_mut();
    // SAFETY: `format` is valid for `waveInOpen`; `event.0` stays alive until after `waveInClose`.
    let rc = unsafe {
        waveInOpen(
            &mut handle,
            WAVE_MAPPER,
            &format,
            event.0 as usize,
            0,
            CALLBACK_EVENT,
        )
    };
    if rc != MMSYSERR_NOERROR || handle.is_null() {
        return Err(());
    }

    // 100 ms rolling buffers (always even byte length).
    let buffer_bytes = (((sample_rate as usize) * 2) / 10).max(320) & !1;
    let mut buffers: Vec<Box<[u8]>> = (0..BUFFER_COUNT)
        .map(|_| vec![0u8; buffer_bytes].into_boxed_slice())
        .collect();
    let headers: Vec<RawWaveHdr> = buffers
        .iter_mut()
        .map(|buf| {
            RawWaveHdr::new(WAVEHDR {
                lpData: buf.as_mut_ptr().cast(),
                dwBufferLength: buf.len() as u32,
                dwBytesRecorded: 0,
                dwUser: 0,
                dwFlags: 0,
                dwLoops: 0,
                lpNext: ptr::null_mut(),
                reserved: 0,
            })
        })
        .collect();

    let mut prepared = 0usize;
    let mut queued: VecDeque<usize> = VecDeque::with_capacity(BUFFER_COUNT);
    let mut setup_ok = true;
    for (idx, hdr) in headers.iter().enumerate() {
        // SAFETY: `hdr` and its pinned buffer live until after unprepare + close.
        if unsafe { waveInPrepareHeader(handle, hdr.as_ptr(), HEADER_SIZE) } != MMSYSERR_NOERROR {
            setup_ok = false;
            break;
        }
        prepared += 1;
        // SAFETY: `hdr` was just prepared against `handle`.
        if unsafe { waveInAddBuffer(handle, hdr.as_ptr(), HEADER_SIZE) } != MMSYSERR_NOERROR {
            setup_ok = false;
            break;
        }
        queued.push_back(idx);
    }

    // SAFETY: `handle` is open and `queued` buffers are prepared and added when `setup_ok` is true.
    let result = if !setup_ok || unsafe { waveInStart(handle) } != MMSYSERR_NOERROR {
        Err(())
    } else {
        'capture: loop {
            while let Some(&idx) = queued.front() {
                let hdr = &headers[idx];
                // SAFETY: `hdr` is live and `is_done` uses volatile read + Acquire fence.
                if !unsafe { hdr.is_done() } {
                    break;
                }
                queued.pop_front();
                let raw = hdr.as_ptr();
                // SAFETY: `WHDR_DONE` is set; driver no longer writes this buffer.
                let recorded = unsafe {
                    (ptr::read_volatile(ptr::addr_of!((*raw).dwBytesRecorded)) as usize)
                        .min(buffer_bytes)
                        & !1
                };
                if recorded > 0 {
                    // SAFETY: `lpData` points to our owned `buffer_bytes` slice.
                    let slice = unsafe {
                        let data = ptr::read_volatile(ptr::addr_of!((*raw).lpData));
                        std::slice::from_raw_parts(data.cast::<u8>(), recorded)
                    };
                    if !on_chunk(slice) {
                        break 'capture Ok(());
                    }
                }
                // SAFETY: header is owned by us before requeue.
                unsafe {
                    ptr::write_volatile(ptr::addr_of_mut!((*raw).dwBytesRecorded), 0);
                }
                // SAFETY: buffer is still prepared and no longer in use.
                if unsafe { waveInAddBuffer(handle, raw, HEADER_SIZE) } != MMSYSERR_NOERROR {
                    break 'capture Err(());
                }
                queued.push_back(idx);
            }
            // Also allow cancellation when idle by invoking `on_chunk(&[])`.
            if !on_chunk(&[]) {
                break Ok(());
            }
            // SAFETY: wait for next completed buffer or poll every 20 ms.
            unsafe {
                WaitForSingleObject(event.0, 20);
            }
        }
    };

    close_input(handle, event, headers, buffers, prepared).and(result)
}

/// Streams queued mono signed 16-bit LE PCM chunks to the default Windows audio output at
/// `sample_rate` Hz. `OutputStreamCmd::Flush` immediately calls `waveOutReset` for instant barge-in.
/// `on_played` receives the byte count of each buffer actually completed by the audio driver
/// (never buffers discarded by `waveOutReset`).
pub fn stream_pcm16_mono_output(
    sample_rate: u32,
    mut next_cmd: impl FnMut() -> OutputStreamCmd,
    mut on_playing: impl FnMut(bool),
    mut on_played: impl FnMut(usize),
) -> Result<(), ()> {
    if sample_rate == 0 || !output_available() {
        return Err(());
    }
    let event = OwnedEvent::new()?;
    let format = pcm_wave_format(sample_rate, 1);
    let mut handle: HWAVEOUT = ptr::null_mut();
    // SAFETY: `format` is valid for `waveOutOpen`; `event.0` lives until after `waveOutClose`.
    let rc = unsafe {
        waveOutOpen(
            &mut handle,
            WAVE_MAPPER,
            &format,
            event.0 as usize,
            0,
            CALLBACK_EVENT,
        )
    };
    if rc != MMSYSERR_NOERROR || handle.is_null() {
        return Err(());
    }

    let mut inflight: VecDeque<(RawWaveHdr, Box<[u8]>)> = VecDeque::new();
    let mut playing = false;
    let mut drain = |inflight: &mut VecDeque<(RawWaveHdr, Box<[u8]>)>, reset: bool| {
        // SAFETY: only a successful reset returns all pending buffers to us.
        if reset && unsafe { waveOutReset(handle) } != MMSYSERR_NOERROR {
            return Err(());
        }
        while let Some((hdr, buf)) = inflight.front() {
            // SAFETY: `hdr` is live and prepared against `handle`.
            if !reset && !unsafe { hdr.is_done() } {
                break;
            }
            // SAFETY: keep both allocations in the queue until WinMM releases the header.
            if unsafe { waveOutUnprepareHeader(handle, hdr.as_ptr(), HEADER_SIZE) }
                != MMSYSERR_NOERROR
            {
                return Err(());
            }
            if !reset {
                on_played(buf.len());
            }
            inflight.pop_front();
        }
        Ok(())
    };

    let result = (|| loop {
        drain(&mut inflight, false)?;
        let mut closing = false;
        loop {
            match next_cmd() {
                OutputStreamCmd::Chunk(mut pcm) => {
                    let aligned = pcm.len() & !1;
                    if aligned == 0 {
                        continue;
                    }
                    pcm.truncate(aligned);
                    let mut owned = pcm.into_boxed_slice();
                    let hdr = RawWaveHdr::new(WAVEHDR {
                        lpData: owned.as_mut_ptr().cast(),
                        dwBufferLength: owned.len() as u32,
                        dwBytesRecorded: 0,
                        dwUser: 0,
                        dwFlags: 0,
                        dwLoops: 0,
                        lpNext: ptr::null_mut(),
                        reserved: 0,
                    });
                    // SAFETY: `hdr` and `owned` stay pinned inside `inflight` until unprepared.
                    let raw = hdr.as_ptr();
                    if unsafe { waveOutPrepareHeader(handle, raw, HEADER_SIZE) } != MMSYSERR_NOERROR
                    {
                        return Err(());
                    }
                    inflight.push_back((hdr, owned));
                    // SAFETY: even a rejected write needs its prepared header unprepared.
                    if unsafe { waveOutWrite(handle, raw, HEADER_SIZE) } != MMSYSERR_NOERROR {
                        return Err(());
                    }
                }
                OutputStreamCmd::Flush => {
                    // Reclaim buffers that actually finished playing before resetting the driver.
                    drain(&mut inflight, false)?;
                    drain(&mut inflight, true)?;
                }
                OutputStreamCmd::Idle => break,
                OutputStreamCmd::Close => {
                    closing = true;
                    break;
                }
            }
        }
        let now_playing = !inflight.is_empty();
        if now_playing != playing {
            playing = now_playing;
            on_playing(playing);
        }
        if closing {
            return drain(&mut inflight, false);
        }
        // SAFETY: wait for driver completion or poll commands every 15 ms.
        unsafe {
            WaitForSingleObject(event.0, 15);
        }
    })();

    let cleanup = close_output(handle, event, inflight);
    if playing {
        on_playing(false);
    }
    result.and(cleanup)
}
