use std::{
    collections::VecDeque,
    ptr,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Media::{
        Audio::{
            HWAVEIN, WAVE_MAPPER, WAVEHDR, waveInAddBuffer, waveInClose, waveInOpen,
            waveInPrepareHeader, waveInReset, waveInStart, waveInStop, waveInUnprepareHeader,
        },
        MMSYSERR_NOERROR,
    },
    System::Threading::WaitForSingleObject,
};

use super::{
    CALLBACK_EVENT, HEADER_SIZE, OwnedEvent, RawWaveHdr, input_available, pcm_wave_format,
};

const PCM_RATE: u32 = 16_000;
const RECORD_LIMIT: Duration = Duration::from_secs(120);
const MAX_PCM_BYTES: usize = RECORD_LIMIT.as_secs() as usize * PCM_RATE as usize * 2;
const BUFFER_COUNT: usize = 4;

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
/// driver rejects `preferred_rate`) until `control` returns `Finish` or `Cancel`,
/// `max_pcm_bytes` is reached, or the 120 s safety limit elapses. `control` receives the PCM
/// recorded so far, which only grows. `started` receives the rate the device records at.
/// Returns `(pcm_bytes, actual_sample_rate)` with even, non-empty PCM length.
pub fn record_pcm16_mono(
    preferred_rate: u32,
    max_pcm_bytes: usize,
    mut control: impl FnMut(&[u8]) -> RecordControl,
    started: impl FnOnce(u32),
) -> Result<(Vec<u8>, u32), RecordError> {
    let byte_limit = max_pcm_bytes.clamp(2, MAX_PCM_BYTES) & !1;
    match control(&[]) {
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
            started(actual_rate);
            let deadline = Instant::now() + RECORD_LIMIT;
            let mut pcm = Vec::with_capacity(byte_limit.min(actual_rate as usize * 2 * 10));
            loop {
                let command = control(&pcm);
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

                // SAFETY: wait briefly for a buffer completion or poll `control` every 25 ms.
                unsafe {
                    WaitForSingleObject(event.0, 25);
                }
            }
        }
    };

    close_input(handle, event, headers, buffers, prepared).map_err(|()| RecordError::Failed)?;
    result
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
