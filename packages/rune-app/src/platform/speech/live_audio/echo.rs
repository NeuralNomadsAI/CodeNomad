//! Removes the assistant's own voice from the microphone with WebRTC's echo canceller.
//!
//! The speaker side notes what it hands to the device and when; the microphone side replays it
//! next to what it hears. The canceller finds the remaining delay of the devices by itself.
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use sonora::{
    AudioProcessing, Config, StreamConfig,
    config::{EchoCanceller, EchoCanceller3Config, TransparentModeType},
};

/// The canceller works on frames of 10 ms.
const FRAME: Duration = Duration::from_millis(10);
/// Beyond this lateness the microphone stalled, and its clock starts again.
const STALL: Duration = Duration::from_millis(200);
/// The canceller follows smaller shifts by itself: correcting them would only chop the audio.
const SLACK: Duration = Duration::from_millis(20);
/// Matched-filter count: `((10 - 1) * 24 + 32) * 4 ms = 992 ms` of delay coverage.
const DELAY_FILTERS: usize = 10;
/// Ignore sub-2 ms rounding jitter on contiguous scheduled speaker chunks.
const GAP_SLACK: Duration = Duration::from_millis(2);
/// Render RMS (in i16 units) treated as active assistant speech.
const ACTIVE_RENDER_RMS: f32 = 300.0;
/// Raw microphone RMS (in i16 units) treated as silent (no acoustic echo).
const SILENT_CAPTURE_RMS: f32 = 150.0;
/// Wait past `DELAY_FILTERS` (992 ms) before trusting zero-echo capture.
const PROBE_WINDOW_FRAMES: u64 = 105;
/// Minimum active render frames before concluding no echo returned.
const PROBE_MIN_ACTIVE_FRAMES: u32 = 25;
/// Active render frames after which `sonora`'s HMM transparent mode takes over (~1.92 s needed).
const HMM_WARMUP_ACTIVE_FRAMES: u32 = 260;
/// ERLE above this threshold indicates real echo converged on a mid-call route change.
const CONVERGED_ERLE_DB: f64 = 3.0;
/// Peak-to-peak amplitude (-120 dBFS, ~0.03 LSB of i16) of broadband anti-denormal dither fed
/// on targets where `sonora::DenormalDisabler` is a no-op (`wasm32`, 32-bit ARM, `arm64ec`).
#[cfg(any(
    not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")),
    test
))]
const DITHER_SCALE: f32 = 2e-6;

/// Causal zero-echo detector covering the gap before `sonora`'s HMM transparent mode activates.
/// `sonora` always keeps processing every frame so mid-call route switches stay live.
#[derive(Debug, Clone, Copy)]
enum NoEchoProbe {
    Probing {
        first_active_frame: Option<u64>,
        active_frames: u32,
        frame_idx: u64,
    },
    NoEcho {
        active_render_frames: u32,
    },
    EchoPossible,
}

impl Default for NoEchoProbe {
    fn default() -> Self {
        Self::Probing {
            first_active_frame: None,
            active_frames: 0,
            frame_idx: 0,
        }
    }
}

impl NoEchoProbe {
    fn step(&mut self, render_rms: f32, mic_rms: f32, erle_db: Option<f64>, muted: bool) -> bool {
        if muted {
            return false;
        }
        let render_active = render_rms >= ACTIVE_RENDER_RMS;
        match self {
            Self::Probing {
                first_active_frame,
                active_frames,
                frame_idx,
            } => {
                *frame_idx += 1;
                if render_active {
                    first_active_frame.get_or_insert(*frame_idx);
                    *active_frames += 1;
                }
                if first_active_frame.is_some() && mic_rms >= SILENT_CAPTURE_RMS {
                    *self = Self::EchoPossible;
                    return false;
                }
                if let Some(first) = *first_active_frame
                    && *frame_idx - first >= PROBE_WINDOW_FRAMES
                    && *active_frames >= PROBE_MIN_ACTIVE_FRAMES
                {
                    *self = Self::NoEcho {
                        active_render_frames: *active_frames,
                    };
                    return true;
                }
                false
            }
            Self::NoEcho {
                active_render_frames,
            } => {
                if render_active {
                    *active_render_frames += 1;
                }
                if erle_db.is_some_and(|erle| erle > CONVERGED_ERLE_DB)
                    || *active_render_frames >= HMM_WARMUP_ACTIVE_FRAMES
                {
                    *self = Self::EchoPossible;
                    return false;
                }
                true
            }
            Self::EchoPossible => false,
        }
    }
}

fn frame_rms_i16(samples: &[i16]) -> f32 {
    let sum: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum / samples.len().max(1) as f64).sqrt() as f32
}

#[derive(Clone)]
pub(super) struct Echo {
    #[cfg(not(target_arch = "wasm32"))]
    epoch: Instant,
    state: Arc<Mutex<State>>,
}

struct State {
    canceller: AudioProcessing,
    capture_in: StreamConfig,
    capture_out: StreamConfig,
    output_rate: u32,
    /// Samples handed to the speaker and not yet replayed next to the microphone.
    playing: VecDeque<i16>,
    /// When the speaker plays the first sample of `playing`.
    starts: Duration,
    /// When the microphone audio already processed ended.
    heard: Option<Duration>,
    /// Microphone samples short of a whole frame.
    partial: Vec<i16>,
    no_echo: NoEchoProbe,
    #[cfg(any(
        not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")),
        test
    ))]
    dither_seed: u32,
}

impl Echo {
    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub(super) fn new(input_rate: u32, output_rate: u32) -> Self {
        Self::new_resampled(input_rate, input_rate, output_rate)
    }

    pub(super) fn new_resampled(
        capture_in_rate: u32,
        capture_out_rate: u32,
        output_rate: u32,
    ) -> Self {
        let config = Config {
            // Notices a headset or hardware AEC, which returns no echo, after two seconds of sound
            // from the assistant; the default mode takes six and erases the user meanwhile.
            echo_canceller: Some(EchoCanceller {
                transparent_mode: TransparentModeType::Hmm,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut aec3 = EchoCanceller3Config::default();
        aec3.delay.num_filters = DELAY_FILTERS;
        let capture_in = StreamConfig::new(capture_in_rate, 1);
        let capture_out = StreamConfig::new(capture_out_rate, 1);
        let output = StreamConfig::new(output_rate, 1);
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            epoch: Instant::now(),
            state: Arc::new(Mutex::new(State {
                canceller: AudioProcessing::builder()
                    .config(config)
                    .echo_canceller3_config(aec3)
                    .capture_config(capture_in)
                    .render_config(output)
                    .build(),
                capture_in,
                capture_out,
                output_rate,
                playing: VecDeque::new(),
                starts: Duration::ZERO,
                heard: None,
                partial: Vec::new(),
                no_echo: NoEchoProbe::default(),
                #[cfg(any(
                    not(any(
                        target_arch = "x86",
                        target_arch = "x86_64",
                        target_arch = "aarch64"
                    )),
                    test
                ))]
                dither_seed: 0x1234_5678,
            })),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Audio about to be handed to the speaker.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn play(&self, pcm: &[u8]) {
        self.play_at(pcm, self.epoch.elapsed());
    }

    /// Audio scheduled to play at monotonic offset `at`.
    pub(super) fn play_at(&self, pcm: &[u8], at: Duration) {
        self.state().play(pcm, at);
    }

    /// The speaker dropped what it had not played yet.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn flush(&self) {
        self.flush_at(self.epoch.elapsed());
    }

    /// The speaker dropped what it had not played yet at monotonic offset `at`.
    pub(super) fn flush_at(&self, at: Duration) {
        self.state().flush(at);
    }

    /// Microphone audio without the assistant's voice, in whole frames. While `muted`, it only
    /// keeps the canceller tuned: the caller sends silence of the returned length.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn hear(&self, pcm: &[u8], muted: bool) -> Vec<u8> {
        self.hear_at(pcm, muted, self.epoch.elapsed())
    }

    /// Microphone audio ending at monotonic offset `at`, cleaned and resampled to `capture_out`.
    pub(super) fn hear_at(&self, pcm: &[u8], muted: bool, at: Duration) -> Vec<u8> {
        self.state().hear(pcm, muted, at)
    }
}

impl State {
    fn play(&mut self, pcm: &[u8], now: Duration) {
        if self.playing.is_empty() {
            self.starts = now;
        }
        let due = self.due(now);
        if due > self.playing.len() + self.output_samples(GAP_SLACK) {
            // The speaker ran dry in the meantime.
            self.playing.resize(due, 0);
        }
        self.playing.extend(samples(pcm));
    }

    fn flush(&mut self, now: Duration) {
        self.playing.truncate(self.due(now));
    }

    /// How much of `playing` the speaker has had the time to play.
    fn due(&self, now: Duration) -> usize {
        self.output_samples(now.saturating_sub(self.starts))
    }

    fn hear(&mut self, pcm: &[u8], muted: bool, now: Duration) -> Vec<u8> {
        let input_frame = self.capture_in.num_frames();
        let output_frame = self.capture_out.num_frames();
        let mut heard = std::mem::take(&mut self.partial);
        heard.extend(samples(pcm));
        let frames = heard.len() / input_frame;
        self.partial = heard.split_off(frames * input_frame);
        if muted {
            // Nothing said while muted may leave with the first frame after it.
            self.partial = vec![0; self.partial.len()];
        }
        if frames == 0 {
            return Vec::new();
        }
        let partial_span = Duration::from_micros(
            self.partial.len() as u64 * 1_000_000 / u64::from(self.capture_in.sample_rate_hz()),
        );
        let mut start = self.captured(FRAME * frames as u32, now.saturating_sub(partial_span));
        let mut clean = vec![0; output_frame];
        let mut out = Vec::with_capacity(frames * output_frame * 2);
        for frame in heard.chunks_exact(input_frame) {
            let played = self.replay(start);
            start += FRAME;
            let done = {
                #[cfg(not(any(
                    target_arch = "x86",
                    target_arch = "x86_64",
                    target_arch = "aarch64"
                )))]
                {
                    self.process_dithered(&played, frame, &mut clean)
                }
                #[cfg(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64"))]
                {
                    let mut unchanged = vec![0; played.len()];
                    self.canceller
                        .process_render_i16(&played, &mut unchanged)
                        .and_then(|()| {
                            self.canceller.process_capture_i16_with_config(
                                frame,
                                &self.capture_in,
                                &self.capture_out,
                                &mut clean,
                            )
                        })
                }
            };
            let erle = self.canceller.statistics().echo_return_loss_enhancement;
            let bypass =
                self.no_echo
                    .step(frame_rms_i16(&played), frame_rms_i16(frame), erle, muted);
            // An echo is better than losing the user's voice.
            if !bypass && done.is_ok() {
                out.extend(clean.iter().flat_map(|sample| sample.to_le_bytes()));
            } else {
                let raw: Vec<u8> = frame
                    .iter()
                    .flat_map(|sample| sample.to_le_bytes())
                    .collect();
                let in_rate = self.capture_in.sample_rate_hz();
                let out_rate = self.capture_out.sample_rate_hz();
                if in_rate == out_rate {
                    out.extend(raw);
                } else {
                    out.extend(super::super::wav::resample_mono(&raw, 1, in_rate, out_rate));
                }
            }
        }
        out
    }

    /// When `span` of microphone audio received at `now` started. Audio arrives in bursts, so
    /// its own length sets the pace and the earliest arrivals set the clock.
    fn captured(&mut self, span: Duration, now: Duration) -> Duration {
        let end = self
            .heard
            .map(|heard| heard + span + span / 100)
            .filter(|&end| end <= now && now - end < STALL)
            .unwrap_or(now);
        self.heard = Some(end);
        end.saturating_sub(span)
    }

    /// What the speaker received during the frame that starts at `start`.
    fn replay(&mut self, start: Duration) -> Vec<i16> {
        let len = self.output_samples(FRAME);
        let mut frame = vec![0; len];
        let late = start.saturating_sub(self.starts);
        if late > SLACK {
            // The speaker played this while the microphone gave nothing.
            let missed = self.output_samples(late).min(self.playing.len());
            self.playing.drain(..missed);
            self.starts = start;
        }
        if self.starts.saturating_sub(start) <= SLACK {
            let ready = self.playing.len().min(len);
            for (slot, sample) in frame.iter_mut().zip(self.playing.drain(..ready)) {
                *slot = sample;
            }
            self.starts += FRAME;
        }
        frame
    }

    fn output_samples(&self, span: Duration) -> usize {
        (span.as_micros() * u128::from(self.output_rate) / 1_000_000) as usize
    }

    #[cfg(any(
        not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")),
        test
    ))]
    fn next_dither(&mut self) -> f32 {
        self.dither_seed = self
            .dither_seed
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        ((self.dither_seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * DITHER_SCALE
    }

    #[cfg(any(
        not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")),
        test
    ))]
    fn process_dithered(
        &mut self,
        played: &[i16],
        frame: &[i16],
        clean: &mut [i16],
    ) -> Result<(), sonora::Error> {
        let render_in: Vec<f32> = played
            .iter()
            .map(|&s| f32::from(s) * (1.0 / 32768.0) + self.next_dither())
            .collect();
        let mut render_out = vec![0.0f32; render_in.len()];
        let capture_in: Vec<f32> = frame
            .iter()
            .map(|&s| f32::from(s) * (1.0 / 32768.0) + self.next_dither())
            .collect();
        let mut capture_out = vec![0.0f32; clean.len()];
        self.canceller
            .process_render_f32(&[&render_in], &mut [&mut render_out])?;
        self.canceller.process_capture_f32_with_config(
            &[&capture_in],
            &self.capture_in,
            &self.capture_out,
            &mut [&mut capture_out],
        )?;
        for (slot, &sample) in clean.iter_mut().zip(&capture_out) {
            *slot = (sample * 32768.0).clamp(-32768.0, 32767.0).round() as i16;
        }
        Ok(())
    }
}

fn samples(pcm: &[u8]) -> impl Iterator<Item = i16> + '_ {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair))
}

#[cfg(test)]
mod tests;
