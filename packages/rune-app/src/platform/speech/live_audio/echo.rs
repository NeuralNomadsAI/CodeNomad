//! Removes the assistant's own voice from the microphone with WebRTC's echo canceller.
//!
//! The speaker side notes what it hands to the device and when; the microphone side replays it
//! next to what it hears. The canceller finds the remaining delay of the devices by itself.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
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

#[derive(Clone)]
pub(super) struct Echo(Arc<Mutex<State>>);

struct State {
    canceller: AudioProcessing,
    input_frame: usize,
    output_rate: u32,
    /// Samples handed to the speaker and not yet replayed next to the microphone.
    playing: VecDeque<i16>,
    /// When the speaker plays the first sample of `playing`.
    starts: Instant,
    /// When the microphone audio already processed ended.
    heard: Option<Instant>,
    /// Microphone samples short of a whole frame.
    partial: Vec<i16>,
}

impl Echo {
    pub(super) fn new(input_rate: u32, output_rate: u32) -> Self {
        let config = Config {
            // The default mode takes six seconds of the assistant's voice to notice a headset.
            echo_canceller: Some(EchoCanceller {
                transparent_mode: TransparentModeType::Hmm,
                ..Default::default()
            }),
            ..Default::default()
        };
        // Until it knows the echo, the canceller expects one as loud as the speaker and erases a
        // headset user. This starts from a weak one; a loud one is learnt within a second.
        let mut tuning = EchoCanceller3Config::default();
        tuning.ep_strength.default_gain = 0.1;
        let (input, output) = (
            StreamConfig::new(input_rate, 1),
            StreamConfig::new(output_rate, 1),
        );
        Self(Arc::new(Mutex::new(State {
            canceller: AudioProcessing::builder()
                .config(config)
                .echo_canceller3_config(tuning)
                .capture_config(input)
                .render_config(output)
                .build(),
            input_frame: input.num_frames(),
            output_rate,
            playing: VecDeque::new(),
            starts: Instant::now(),
            heard: None,
            partial: Vec::new(),
        })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Audio about to be handed to the speaker.
    pub(super) fn play(&self, pcm: &[u8]) {
        self.state().play(pcm, Instant::now());
    }

    /// The speaker dropped what it had not played yet.
    pub(super) fn flush(&self) {
        self.state().flush(Instant::now());
    }

    /// Microphone audio without the assistant's voice, in whole frames. While `muted`, it only
    /// keeps the canceller tuned: the caller sends silence of the returned length.
    pub(super) fn hear(&self, pcm: &[u8], muted: bool) -> Vec<u8> {
        self.state().hear(pcm, muted, Instant::now())
    }
}

impl State {
    fn play(&mut self, pcm: &[u8], now: Instant) {
        if self.playing.is_empty() {
            self.starts = now;
        }
        let due = self.due(now);
        if due > self.playing.len() {
            // The speaker ran dry in the meantime.
            self.playing.resize(due, 0);
        }
        self.playing.extend(samples(pcm));
    }

    fn flush(&mut self, now: Instant) {
        self.playing.truncate(self.due(now));
    }

    /// How much of `playing` the speaker has had the time to play.
    fn due(&self, now: Instant) -> usize {
        self.output_samples(now.saturating_duration_since(self.starts))
    }

    fn hear(&mut self, pcm: &[u8], muted: bool, now: Instant) -> Vec<u8> {
        let mut heard = std::mem::take(&mut self.partial);
        heard.extend(samples(pcm));
        let frames = heard.len() / self.input_frame;
        self.partial = heard.split_off(frames * self.input_frame);
        if muted {
            // Nothing said while muted may leave with the first frame after it.
            self.partial = vec![0; self.partial.len()];
        }
        let mut start = self.captured(FRAME * frames as u32, now);
        let mut clean = vec![0; self.input_frame];
        let mut out = Vec::with_capacity(heard.len() * 2);
        for frame in heard.chunks_exact(self.input_frame) {
            let played = self.replay(start);
            start += FRAME;
            let mut unchanged = vec![0; played.len()];
            let done = self
                .canceller
                .process_render_i16(&played, &mut unchanged)
                .and_then(|()| self.canceller.process_capture_i16(frame, &mut clean));
            // An echo is better than losing the user's voice.
            let samples = if done.is_ok() { &clean[..] } else { frame };
            out.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        }
        out
    }

    /// When `span` of microphone audio received at `now` started. Audio arrives in bursts, so
    /// its own length sets the pace and the earliest arrivals set the clock.
    fn captured(&mut self, span: Duration, now: Instant) -> Instant {
        let end = self
            .heard
            .map(|heard| heard + span + span / 100)
            .filter(|&end| end <= now && now - end < STALL)
            .unwrap_or(now);
        self.heard = Some(end);
        end.checked_sub(span).unwrap_or(end)
    }

    /// What the speaker received during the frame that starts at `start`.
    fn replay(&mut self, start: Instant) -> Vec<i16> {
        let len = self.output_samples(FRAME);
        let mut frame = vec![0; len];
        let late = start.saturating_duration_since(self.starts);
        if late > SLACK {
            // The speaker played this while the microphone gave nothing.
            let missed = self.output_samples(late).min(self.playing.len());
            self.playing.drain(..missed);
            self.starts = start;
        }
        if self.starts.saturating_duration_since(start) <= SLACK {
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

    /// Runs a call where the `assistant`, if it speaks, reaches the microphone 130 ms later at
    /// that level, and the user speaks from the second `user`. Returns the loudness of the
    /// microphone and of the cleaned audio over the two seconds that follow `measured`.
    fn call(assistant: Option<f32>, user: Option<u32>, measured: usize) -> (f64, f64) {
        const SECONDS: u32 = 8;
        let (input, output) = (16_000, 24_000);
        let spoken = voice(output, SECONDS, 7);
        let said = voice(input, SECONDS, 99);
        let echo = Echo::new(input, output);
        let mut echo = echo.state();
        let t0 = Instant::now();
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
                    let back = at.checked_sub(input * 130 / 1000);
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
        let (mic, clean) = call(LOUDSPEAKER, None, 6);
        assert!(clean < mic * 0.1, "echo {mic:.0}, left {clean:.0}");
    }

    #[test]
    fn the_user_is_still_heard_alone_and_over_the_assistant() {
        let (mic, clean) = call(None, Some(0), 6);
        assert!(clean > mic * 0.7, "alone: {mic:.0}, kept {clean:.0}");
        let (_, clean) = call(LOUDSPEAKER, Some(0), 6);
        assert!(
            clean > mic * 0.4,
            "over the assistant: {mic:.0}, kept {clean:.0}"
        );
    }

    #[test]
    fn a_headset_user_can_interrupt_the_first_sentence() {
        let (mic, clean) = call(HEADSET, Some(2), 2);
        assert!(clean > mic * 0.4, "spoke {mic:.0}, kept {clean:.0}");
    }

    #[test]
    fn audio_dropped_by_an_interruption_is_no_longer_expected() {
        let echo = Echo::new(16_000, 24_000);
        let mut echo = echo.state();
        let t0 = Instant::now();
        echo.play(&bytes(&[1; 24_000]), t0);
        echo.flush(t0 + STEP);
        assert_eq!(echo.playing.len(), 2_400);
    }

    #[test]
    fn microphone_bursts_do_not_move_the_clock() {
        let echo = Echo::new(16_000, 24_000);
        let mut echo = echo.state();
        let (t0, half) = (Instant::now(), STEP / 2);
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
        let t0 = Instant::now();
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
        let t0 = Instant::now();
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
            echo.hear(&bytes(&[900; 100]), true, Instant::now())
                .is_empty()
        );
        assert_eq!(echo.partial, vec![0; 100]);
    }
}
