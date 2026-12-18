//! Windows waveform audio capture (16 kHz mono 16-bit PCM) and PCM playback via `winmm`
//! (`waveIn*` / `waveOut*`), with zero extra crates, zero console windows, and instant cancel.
#![cfg(windows)]

mod capture;
mod mci;
mod playback;

pub use capture::{RecordControl, RecordError, record_pcm16_mono, stream_pcm16_mono_input};
pub use mci::play_mp3_bytes;
pub use playback::{OutputStreamCmd, play_pcm16, stream_pcm16_mono_output};

use std::{
    ptr,
    sync::atomic::{Ordering, fence},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Media::Audio::{
        WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEHDR, WHDR_DONE, waveInGetNumDevs, waveOutGetNumDevs,
    },
    System::Threading::CreateEventW,
};

const CALLBACK_EVENT: u32 = 0x0005_0000;
const HEADER_SIZE: u32 = std::mem::size_of::<WAVEHDR>() as u32;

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
