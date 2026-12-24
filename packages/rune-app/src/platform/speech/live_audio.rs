//! Real-time full-duplex PCM16 streaming audio for Live Voice Conversation
//! (Windows `winmm`, macOS and iOS AudioToolbox, Android `AudioRecord` and `AudioTrack`, Linux
//! recorder and player pipes, Web `AudioContext`, and test mock).
#[cfg(target_os = "android")]
mod android;
#[cfg(any(target_os = "windows", all(unix, not(target_os = "android"))))]
mod echo;
#[cfg(any(target_os = "windows", target_os = "macos", mobile))]
mod native;
#[cfg(test)]
pub(crate) mod test_mock;
#[cfg(all(unix, not(any(target_os = "macos", mobile))))]
mod unix;
#[cfg(target_arch = "wasm32")]
mod web;

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{Receiver, Sender, Wake, bounded};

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

#[cfg(any(target_os = "macos", mobile))]
pub(super) enum OutputStreamCmd {
    Chunk(Vec<u8>),
    Flush,
    Idle,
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
    /// A silent call: its handle, where its microphone and speaker report, and what to play.
    fn new() -> (Self, Sender<LiveAudioEvent>, Receiver<LiveOutputCommand>) {
        let (event_tx, events) = bounded(128);
        let (output_tx, output_rx) = bounded(128);
        let handle = Self {
            events,
            muted: Arc::default(),
            input_level: Arc::default(),
            output_level: Arc::default(),
            played_bytes: Arc::default(),
            flush_generation: Arc::default(),
            output_tx,
            flush_hook: None,
            close_fn: None,
        };
        (handle, event_tx, output_rx)
    }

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

fn zero_pcm_base64(byte_len: usize) -> String {
    let aligned = (byte_len & !1).max(2);
    STANDARD.encode(vec![0u8; aligned])
}

fn send_event(tx: &Sender<LiveAudioEvent>, event: LiveAudioEvent) {
    if matches!(event, LiveAudioEvent::Error(_)) {
        // Other producers keep the channel open, so the consumer needs the terminal event.
        let _ = tx.force_send(event);
    } else {
        let _ = tx.try_send(event);
    }
}

/// Whether a call can be made here once a microphone and an output are connected. On desktop
/// `live_audio_available` answers for the devices there now; elsewhere, for the platform.
pub fn live_audio_supported() -> bool {
    #[cfg(all(unix, not(any(target_os = "macos", mobile, test))))]
    {
        return unix::available();
    }
    #[allow(unreachable_code)]
    {
        cfg!(any(windows, target_os = "macos", test)) || live_audio_available()
    }
}

pub fn live_audio_available() -> bool {
    #[cfg(all(unix, not(any(target_os = "macos", mobile, test))))]
    {
        return super::microphone_available() && super::playback_available() && unix::available();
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
    #[cfg(any(target_os = "windows", target_os = "macos", mobile))]
    {
        native::start(input_rate, output_rate, send_silence_when_muted, wake)
    }
    #[cfg(all(unix, not(any(target_os = "macos", mobile))))]
    {
        unix::start(input_rate, output_rate, send_silence_when_muted, wake)
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::start(input_rate, output_rate, send_silence_when_muted, wake)
    }
}
