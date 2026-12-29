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
/// Peak-to-peak amplitude (-120 dBFS, ~0.03 LSB of i16) of broadband anti-denormal dither fed
/// on targets where `sonora::DenormalDisabler` is a no-op (`wasm32`, 32-bit ARM, `arm64ec`).
#[cfg(any(
    not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")),
    test
))]
const DITHER_SCALE: f32 = 2e-6;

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
            // An echo is better than losing the user's voice.
            if done.is_ok() {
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
mod tests {
    use super::*;

    const STEP: Duration = Duration::from_millis(100);

    /// Noise whose loudness moves like syllables.
    fn voice(rate: u32, seconds: u32, mut seed: u32) -> Vec<i16> {
        let mut last = 0.0f32;
        (0..rate * seconds)
            .map(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                last = last * 0.8 + (seed as f32 / u32::MAX as f32 - 0.5) * 0.4;
                let syllable = (i as f32 / rate as f32 * 4.0 * std::f32::consts::TAU).sin();
                (last * syllable.max(0.0) * 20_000.0) as i16
            })
            .collect()
    }

    fn bytes(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    fn rms(samples: impl Iterator<Item = i16>) -> f64 {
        let (sum, count) = samples.fold((0.0, 0u32), |(sum, count), s| {
            (sum + f64::from(s) * f64::from(s), count + 1)
        });
        (sum / f64::from(count.max(1))).sqrt()
    }

    /// The speaker reaches the microphone at 40 % of its level.
    const LOUDSPEAKER: Option<f32> = Some(0.4);
    const HEADSET: Option<f32> = Some(0.0);

    /// Runs a call where the `assistant`, if it speaks, reaches the microphone `delay_ms` later at
    /// that level, and the user speaks from the second `user`. Returns the loudness of the
    /// microphone and of the cleaned audio over the two seconds that follow `measured`.
    fn call(
        assistant: Option<f32>,
        user: Option<u32>,
        measured: usize,
        delay_ms: u32,
    ) -> (f64, f64) {
        const SECONDS: u32 = 8;
        let (input, output) = (16_000, 24_000);
        let spoken = voice(output, SECONDS, 7);
        let said = voice(input, SECONDS, 99);
        let echo = Echo::new(input, output);
        let mut echo = echo.state();
        let t0 = Duration::from_secs(1);
        let (mut mic, mut clean) = (Vec::new(), Vec::new());
        for step in 0..SECONDS * 10 {
            // The provider sends 200 ms at once, ahead of the playback.
            if assistant.is_some() && step.is_multiple_of(2) {
                let from = (step * output / 10) as usize;
                let chunk = &spoken[from..from + output as usize / 5];
                echo.play(&bytes(chunk), t0 + STEP * step);
            }
            let heard: Vec<i16> = (0..input / 10)
                .map(|i| {
                    let at = step * input / 10 + i;
                    let back = at.checked_sub(input * delay_ms / 1000);
                    let echo = back.zip(assistant).map_or(0.0, |(at, level)| {
                        f32::from(spoken[(at * output / input) as usize]) * level
                    });
                    let speaks = user.is_some_and(|from| at >= from * input);
                    let own = if speaks { said[at as usize] } else { 0 };
                    echo as i16 + own
                })
                .collect();
            clean.extend(echo.hear(&bytes(&heard), false, t0 + STEP * (step + 1)));
            mic.extend(heard);
        }
        let (from, to) = (input as usize * measured, input as usize * (measured + 2));
        (
            rms(mic[from..to].iter().copied()),
            rms(samples(&clean[from * 2..to * 2])),
        )
    }

    #[test]
    fn the_assistant_is_not_heard_through_the_microphone() {
        for from in [0, 6] {
            let (mic, clean) = call(LOUDSPEAKER, None, from, 130);
            assert!(clean < mic * 0.1, "{from} s: {mic:.0}, left {clean:.0}");
        }
    }

    #[test]
    fn long_delay_echo_is_cancelled() {
        let (mic, clean) = call(LOUDSPEAKER, None, 2, 600);
        assert!(clean < mic * 0.1, "600 ms: {mic:.0}, left {clean:.0}");
    }

    #[test]
    fn resampled_capture_cancels_echo() {
        const SECONDS: u32 = 6;
        let (cap_in, cap_out, output) = (24_000, 16_000, 24_000);
        let spoken = voice(output, SECONDS, 17);
        let echo = Echo::new_resampled(cap_in, cap_out, output);
        let t0 = Duration::from_secs(1);
        let mut played_end = 0usize;
        let (mut cursor, mut mic, mut clean) = (0usize, Vec::new(), Vec::new());
        while cursor + 2048 <= spoken.len() {
            let now = t0 + Duration::from_secs_f64((cursor + 2048) as f64 / f64::from(cap_in));
            while played_end < spoken.len()
                && played_end as f64 / f64::from(output)
                    <= (cursor + 2048) as f64 / f64::from(cap_in) + 0.2
            {
                let end = (played_end + 4800).min(spoken.len());
                let start_at = t0 + Duration::from_secs_f64(played_end as f64 / f64::from(output));
                echo.play_at(&bytes(&spoken[played_end..end]), start_at);
                played_end = end;
            }
            let delay = (cap_in * 130 / 1000) as usize;
            let heard: Vec<i16> = (cursor..cursor + 2048)
                .map(|i| {
                    i.checked_sub(delay)
                        .map_or(0, |at| (f32::from(spoken[at]) * 0.4) as i16)
                })
                .collect();
            clean.extend(echo.hear_at(&bytes(&heard), false, now));
            mic.extend(heard);
            cursor += 2048;
        }
        let mic_rms = rms(mic[cap_in as usize * 2..].iter().copied());
        let clean_rms = rms(samples(&clean[cap_out as usize * 4..]));
        assert!(
            clean_rms < mic_rms * 0.1,
            "resampled: {mic_rms:.0}, left {clean_rms:.0}"
        );
    }

    #[test]
    fn the_user_is_still_heard_alone_and_over_the_assistant() {
        let (mic, clean) = call(None, Some(0), 6, 130);
        assert!(clean > mic * 0.7, "alone: {mic:.0}, kept {clean:.0}");
        let (_, clean) = call(LOUDSPEAKER, Some(0), 6, 130);
        assert!(
            clean > mic * 0.4,
            "over the assistant: {mic:.0}, kept {clean:.0}"
        );
    }

    #[test]
    fn a_headset_user_is_heard_over_the_assistant_after_four_seconds() {
        for from in [0, 2, 4] {
            let (mic, clean) = call(HEADSET, Some(from), 4, 130);
            assert!(clean > mic * 0.7, "{from} s: {mic:.0}, kept {clean:.0}");
        }
    }

    #[test]
    fn audio_dropped_by_an_interruption_is_no_longer_expected() {
        let echo = Echo::new(16_000, 24_000);
        let mut echo = echo.state();
        let t0 = Duration::from_secs(1);
        echo.play(&bytes(&[1; 24_000]), t0);
        echo.flush(t0 + STEP);
        assert_eq!(echo.playing.len(), 2_400);
    }

    #[test]
    fn microphone_bursts_do_not_move_the_clock() {
        let echo = Echo::new(16_000, 24_000);
        let mut echo = echo.state();
        let (t0, half) = (Duration::from_secs(1), STEP / 2);
        echo.captured(half, t0);
        for burst in 1..20 {
            let now = t0 + STEP * burst;
            let first = echo.captured(half, now);
            let second = echo.captured(half, now);
            assert!(now - first >= STEP - 2 * FRAME / 10, "{:?}", now - first);
            assert_eq!(now - second, half);
        }
    }

    #[test]
    fn a_microphone_that_starts_late_or_stalls_catches_up_with_the_speaker() {
        let echo = Echo::new(16_000, 24_000);
        let mut echo = echo.state();
        let t0 = Duration::from_secs(1);
        // Each sample holds the millisecond at which it plays.
        let spoken: Vec<i16> = (0..48_000).map(|i| (i / 24) as i16).collect();
        echo.play(&bytes(&spoken), t0);
        for now in [500, 600, 1_500] {
            echo.hear(&bytes(&[0; 1_600]), false, t0 + Duration::from_millis(now));
            assert_eq!(echo.playing.front(), Some(&(now as i16)));
        }
    }

    #[test]
    fn a_late_arrival_leaves_no_lasting_shift() {
        let echo = Echo::new(16_000, 24_000);
        let mut echo = echo.state();
        let t0 = Duration::from_secs(1);
        let spoken: Vec<i16> = (0..480_000).map(|i| (i / 24) as i16).collect();
        echo.play(&bytes(&spoken), t0);
        echo.hear(&bytes(&[0; 1_600]), false, t0 + STEP);
        for step in 0..=120 {
            let now = t0 + Duration::from_millis(280) + STEP * step;
            echo.hear(&bytes(&[0; 1_600]), false, now);
        }
        let front = echo.playing.front().copied().unwrap_or_default();
        assert!((12_260..=12_300).contains(&front), "{front}");
    }

    #[test]
    fn a_partial_frame_said_while_muted_is_erased() {
        let echo = Echo::new(16_000, 24_000);
        let mut echo = echo.state();
        assert!(
            echo.hear(&bytes(&[900; 100]), true, Duration::from_secs(1))
                .is_empty()
        );
        assert_eq!(echo.partial, vec![0; 100]);
    }

    #[test]
    fn dithered_path_preserves_silence_and_cancels_echo() {
        let echo = Echo::new_resampled(24_000, 16_000, 24_000);
        let mut echo = echo.state();
        let zero = [0i16; 240];
        let mut clean = [0i16; 160];
        for _ in 0..20 {
            echo.process_dithered(&zero, &zero, &mut clean).unwrap();
            assert!(clean.iter().all(|&s| s == 0));
        }

        const SECONDS: u32 = 4;
        let spoken = voice(24_000, SECONDS, 31);
        let delay = (24_000 * 130 / 1000) as usize;
        let (mut mic, mut out) = (Vec::new(), Vec::new());
        for step in 0..SECONDS as usize * 100 {
            let from = step * 240;
            let played = &spoken[from..from + 240];
            let frame: Vec<i16> = (from..from + 240)
                .map(|i| {
                    i.checked_sub(delay)
                        .map_or(0, |at| (f32::from(spoken[at]) * 0.4) as i16)
                })
                .collect();
            echo.process_dithered(played, &frame, &mut clean).unwrap();
            mic.extend(frame);
            out.extend_from_slice(&clean);
        }
        let mic_rms = rms(mic[24_000 * 2..].iter().copied());
        let clean_rms = rms(out[16_000 * 2..].iter().copied());
        assert!(
            clean_rms < mic_rms * 0.1,
            "dithered: {mic_rms:.0}, left {clean_rms:.0}"
        );
    }
}
