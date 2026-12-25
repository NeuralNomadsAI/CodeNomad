//! Cuts the microphone stream of a Direct thread into utterances. Time is counted in the bytes
//! heard: 16 kHz mono PCM16.

/// Bytes in a millisecond.
const MS: usize = 32;
const PRE_ROLL: usize = 600 * MS;
const ONSET: usize = 200 * MS;
/// Longer while a message is read, so what echo cancellation leaves of it starts nothing.
const ONSET_OVER_READING: usize = 300 * MS;
const QUIET: usize = 1_400 * MS;
/// A longer utterance is handed over in parts.
const MAX_UTTERANCE: usize = 45_000 * MS;

// Levels are those of `InputPcm`: four times the true RMS.
const LEAST_SPEECH: f32 = 0.04;
const LEAST_SPEECH_OVER_READING: f32 = 0.08;
const LEAST_FLOOR: f32 = 0.01;

#[derive(Debug)]
pub(super) enum Heard {
    Started,
    /// An utterance, or a finished part of a long one.
    Speech(Vec<u8>),
}

#[derive(Default)]
pub(super) struct Detector {
    /// Level of the background noise.
    floor: f32,
    /// The pre-roll, then the utterance.
    audio: Vec<u8>,
    voiced: usize,
    quiet: usize,
    speaking: bool,
}

impl Detector {
    pub(super) fn speaking(&self) -> bool {
        self.speaking
    }

    /// Forgets the current utterance, not the noise floor.
    pub(super) fn discard(&mut self) {
        *self = Self {
            floor: self.floor,
            ..Self::default()
        };
    }

    pub(super) fn hear(&mut self, pcm: &[u8], level: f32, reading: bool) -> Option<Heard> {
        // Falls at once to a quieter level and rises 2 % per 100 ms, absorbing a steady noise.
        let rise = 1.02f32.powf(pcm.len() as f32 / (100 * MS) as f32);
        self.floor = (self.floor * rise).min(level).max(LEAST_FLOOR);
        let (least, onset) = if reading {
            (LEAST_SPEECH_OVER_READING, ONSET_OVER_READING)
        } else {
            (LEAST_SPEECH, ONSET)
        };
        let ease = if self.speaking { 0.6 } else { 1.0 };
        let voiced = level > least.max(3.0 * self.floor) * ease;
        self.audio.extend_from_slice(pcm);
        if !self.speaking {
            // A short dip between syllables only delays the start.
            self.voiced = if voiced {
                self.voiced + pcm.len()
            } else {
                self.voiced.saturating_sub(pcm.len())
            };
            let keep = PRE_ROLL + self.voiced;
            self.audio.drain(..self.audio.len().saturating_sub(keep));
            if self.voiced < onset {
                return None;
            }
            self.speaking = true;
            self.quiet = 0;
            return Some(Heard::Started);
        }
        self.quiet = if voiced { 0 } else { self.quiet + pcm.len() };
        if self.quiet >= QUIET {
            self.speaking = false;
            self.voiced = 0;
        } else if self.audio.len() < MAX_UTTERANCE {
            return None;
        }
        Some(Heard::Speech(std::mem::take(&mut self.audio)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `ms` of audio at `level` and returns how often speech started, and the utterances.
    fn feed(detector: &mut Detector, ms: usize, level: f32, reading: bool) -> (usize, Vec<usize>) {
        let (mut starts, mut speech) = (0, Vec::new());
        for _ in 0..ms / 20 {
            match detector.hear(&[0; 20 * MS], level, reading) {
                Some(Heard::Started) => starts += 1,
                Some(Heard::Speech(audio)) => speech.push(audio.len() / MS),
                None => {}
            }
        }
        (starts, speech)
    }

    #[test]
    fn a_short_word_is_kept_and_a_cough_is_ignored() {
        let mut detector = Detector::default();
        feed(&mut detector, 1_000, 0.0, false);
        assert_eq!(feed(&mut detector, 140, 0.5, false), (0, vec![]));
        assert_eq!(feed(&mut detector, 2_000, 0.0, false), (0, vec![]));
        assert_eq!(feed(&mut detector, 240, 0.3, false).0, 1);
        let (_, speech) = feed(&mut detector, 1_500, 0.0, false);
        // Pre-roll, word and the closing quiet.
        assert_eq!(speech, [600 + 240 + 1_400]);
    }

    #[test]
    fn a_pause_inside_a_sentence_does_not_end_it() {
        let mut detector = Detector::default();
        assert_eq!(feed(&mut detector, 500, 0.3, false), (1, vec![]));
        assert_eq!(feed(&mut detector, 1_200, 0.0, false), (0, vec![]));
        assert_eq!(feed(&mut detector, 500, 0.3, false), (0, vec![]));
        assert_eq!(feed(&mut detector, 1_400, 0.0, false).1.len(), 1);
    }

    #[test]
    fn a_steady_noise_is_absorbed() {
        let mut detector = Detector::default();
        let (starts, speech) = feed(&mut detector, 30_000, 0.1, false);
        assert_eq!((starts, speech.len()), (1, 1));
        assert!(!detector.speaking());
    }

    #[test]
    fn speech_must_be_louder_while_a_message_is_read() {
        let mut detector = Detector::default();
        assert_eq!(feed(&mut detector, 1_000, 0.06, true).0, 0);
        assert_eq!(feed(&mut detector, 280, 0.2, true).0, 0);
        assert_eq!(feed(&mut detector, 20, 0.2, true).0, 1);
    }
}
