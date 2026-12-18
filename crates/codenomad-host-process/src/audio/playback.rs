use std::{
    collections::VecDeque,
    ptr,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Media::{
        Audio::{
            HWAVEOUT, WAVE_MAPPER, WAVEHDR, waveOutClose, waveOutOpen, waveOutPrepareHeader,
            waveOutReset, waveOutUnprepareHeader, waveOutWrite,
        },
        MMSYSERR_NOERROR,
    },
    System::Threading::WaitForSingleObject,
};

use super::{
    CALLBACK_EVENT, HEADER_SIZE, OwnedEvent, RawWaveHdr, output_available, pcm_wave_format,
};

/// Command passed to [`stream_pcm16_mono_output`] for real-time assistant audio playback.
pub enum OutputStreamCmd {
    Chunk(Vec<u8>),
    Flush,
    Idle,
    Close,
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
