//! Reads the agent's messages aloud: through the microphone's live stream, whose echo cancellation
//! keeps the reading out of the microphone, or through the player when the talk has none.

use std::{collections::VecDeque, time::Duration};

use codenomad_client::{
    Receiver, Sender, TryRecvError, Wake, bounded,
    direct::DirectMessage,
    runtime::Instant,
    settings::speech::SpeechTtsFormat,
    speech::{LIVE_PCM_MIME, SpeechApiError, SynthesizeSpeechRequest, synthesize_stream},
};
use rune_theme_codenomad::markdown;

use crate::{
    backend::Backend,
    platform::{
        self,
        speech::{PlaybackHandle, live_audio::LiveAudioHandle, playback, wav},
    },
};

pub(super) const OUTPUT_RATE: u32 = 24_000;
/// 200 ms of output.
const CHUNK: usize = 9_600;
const CHUNK_TIME: Duration = Duration::from_millis(200);
/// What must have arrived before a piece still being synthesized starts, against a slow network.
const START: usize = 2 * CHUNK;
/// The device's queue is bounded.
const AHEAD: Duration = Duration::from_secs(1);
/// The speaker finishes later than the audio handed to it.
const TAIL: Duration = Duration::from_millis(300);
const PIECE_CHARS: usize = 300;

pub(super) enum Source {
    Server(Backend),
    Device,
}

type Pcm = Result<Vec<u8>, SpeechApiError>;

/// The audio of a piece as it arrives, until its sender closes.
pub(super) struct Synthesis {
    pub(super) _cancel: Sender<()>,
    pub(super) audio: Receiver<Pcm>,
}

/// A piece of a message, kept until it was heard to its end so that it can start again.
pub(super) struct Piece {
    pub(super) message: String,
    pub(super) pcm: Vec<u8>,
    /// What brings the rest of `pcm`.
    pub(super) synthesis: Option<Synthesis>,
    /// Bytes handed to the live stream: none before it is heard, nor once paused.
    pub(super) sent: usize,
}

#[derive(Default)]
pub(super) struct Reading {
    /// `None` when nothing can read.
    pub(super) voice: Option<Source>,
    /// Pieces still to synthesize, each with its message.
    pub(super) queue: VecDeque<(String, String)>,
    /// The piece synthesized ahead.
    pub(super) next: Option<Piece>,
    /// The piece being heard, or waiting to start.
    pub(super) current: Option<Piece>,
    /// When the audio handed to the device has been played.
    pub(super) ends: Option<Instant>,
    /// The current piece in the player, without a live stream.
    pub(super) playing: Option<PlaybackHandle>,
    /// The last message some of which was heard.
    heard: Option<String>,
    /// Playback was paused in the middle of `current` and resumes from `sent`.
    pub(super) paused: bool,
}

impl Source {
    fn synthesize(&self, text: String, language: Option<&'static str>, wake: &Wake) -> Synthesis {
        let (cancel, cancelled) = bounded(1);
        let (tx, audio) = bounded(64);
        let wake = wake.clone();
        let server = match self {
            Self::Server(backend) => Some(backend.clone()),
            Self::Device => None,
        };
        platform::spawn(async move {
            let work = async {
                match server {
                    Some(backend) => from_server(&backend, text, &tx, &wake).await,
                    None => {
                        let (_cancel, replies) =
                            playback::synthesize_device(text, language, wake.clone());
                        let audio = replies.recv().await.map_err(|_| SpeechApiError::Failed)??;
                        send_whole(audio, &tx).await
                    }
                }
            };
            let result = platform::reads::cancellable(&cancelled, work).await;
            if let Some(Err(error)) = result {
                let _ = tx.send(Err(error)).await;
            }
            drop(tx);
            wake();
        });
        Synthesis {
            _cancel: cancel,
            audio,
        }
    }
}

async fn from_server(
    backend: &Backend,
    text: String,
    tx: &Sender<Pcm>,
    wake: &Wake,
) -> Result<(), SpeechApiError> {
    let request = SynthesizeSpeechRequest {
        text,
        format: Some(SpeechTtsFormat::Wav),
        live: true,
    };
    let stream = synthesize_stream(backend, request).await?;
    if stream.mime_type != LIVE_PCM_MIME {
        let audio = stream.buffered().await?;
        return send_whole(playback::Audio::Buffered(audio), tx).await;
    }
    // The network may cut a sample in two.
    let mut half = None;
    stream
        .read_chunks(|chunk| {
            let mut pcm: Vec<u8> = half.take().into_iter().collect();
            pcm.extend_from_slice(chunk);
            if pcm.len() % 2 == 1 {
                half = pcm.pop();
            }
            async move {
                tx.send(Ok(pcm)).await.map_err(|_| SpeechApiError::Failed)?;
                wake();
                Ok(())
            }
        })
        .await
        .map(drop)
}

async fn send_whole(audio: playback::Audio, tx: &Sender<Pcm>) -> Result<(), SpeechApiError> {
    let pcm = output_pcm(audio).ok_or(SpeechApiError::Failed)?;
    tx.send(Ok(pcm)).await.map_err(|_| SpeechApiError::Failed)
}

impl Piece {
    /// Takes the audio that arrived. `false` when the rest will not come.
    fn receive(&mut self) -> bool {
        while let Some(synthesis) = &self.synthesis {
            match synthesis.audio.try_recv() {
                Ok(Ok(pcm)) => self.pcm.extend_from_slice(&pcm),
                Err(TryRecvError::Empty) => break,
                result => {
                    self.synthesis = None;
                    return result.is_err();
                }
            }
        }
        true
    }
}

fn output_pcm(audio: playback::Audio) -> Option<Vec<u8>> {
    match audio {
        playback::Audio::Buffered(audio) => {
            let wav = wav::parse_pcm16_wav(&audio.bytes)?;
            Some(wav::resample_mono(
                &wav.pcm,
                wav.channels,
                wav.sample_rate,
                OUTPUT_RATE,
            ))
        }
        #[cfg(target_arch = "wasm32")]
        playback::Audio::Streaming(..) => None,
    }
}

fn after_last(text: &str, is: impl Fn(char) -> bool) -> Option<usize> {
    let found = text.char_indices().rfind(|&(_, c)| is(c));
    found.map(|(at, c)| at + c.len_utf8())
}

/// Cuts a long text at sentence ends, so each piece is quick to synthesize.
fn pieces(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        text = text.trim_start();
        if text.is_empty() {
            return None;
        }
        let end = match text.char_indices().nth(PIECE_CHARS) {
            None => text.len(),
            Some((limit, _)) => {
                let head = &text[..limit];
                after_last(head, |c| ".!?…。！？\n".contains(c))
                    .or_else(|| after_last(head, char::is_whitespace))
                    .unwrap_or(limit)
            }
        };
        let (piece, rest) = text.split_at(end);
        text = rest;
        Some(piece.trim_end())
    })
}

impl Reading {
    pub(super) fn add(&mut self, message: &DirectMessage) {
        let mut text = markdown::plain_text(&message.text, true);
        for choice in &message.choices {
            text.push('\n');
            text.push_str(&choice.label);
        }
        self.queue
            .extend(pieces(&text).map(|piece| (message.id.clone(), piece.to_owned())));
    }

    /// The speaker still plays, and a microphone may hear it.
    pub(super) fn audible(&self) -> bool {
        self.playing.is_some() || self.tail_left().is_some()
    }

    /// How long the audio handed to the live stream is still heard.
    pub(super) fn tail_left(&self) -> Option<Duration> {
        let left = (self.ends? + TAIL).saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some(left)
    }

    pub(super) fn pending(&self) -> bool {
        self.voice.is_some()
            && (self.audible()
                || !self.queue.is_empty()
                || self.current.is_some()
                || self.next.is_some())
    }

    /// Silences the live stream at once. The piece being heard resumes from where playback paused
    /// at the next [`Self::advance`] that is not held.
    pub(super) fn pause(&mut self, audio: &LiveAudioHandle) {
        self.retire();
        audio.flush_playback();
        let unplayed = self.ends.take().map_or(Duration::ZERO, |ends| {
            ends.saturating_duration_since(Instant::now())
        });
        let unplayed_bytes =
            ((unplayed.as_micros() * u128::from(2 * OUTPUT_RATE) / 1_000_000) as usize) & !1;
        if let Some(piece) = &mut self.current {
            piece.sent = piece.sent.saturating_sub(unplayed_bytes);
        }
        self.paused = self.current.is_some();
    }

    /// Words were said: what is left of the message being heard is not read.
    pub(super) fn skip(&mut self) {
        let Some(heard) = self.heard.take() else {
            return;
        };
        self.queue.retain(|(id, _)| *id != heard);
        self.current.take_if(|piece| piece.message == heard);
        if self.current.is_none() {
            self.paused = false;
        }
        self.next.take_if(|piece| piece.message == heard);
    }

    /// Stops playing and drops everything left to read.
    pub(super) fn stop(&mut self, audio: Option<&LiveAudioHandle>) {
        if let Some(audio) = audio {
            audio.flush_playback();
        }
        *self = Self {
            voice: self.voice.take(),
            ..Self::default()
        };
    }

    /// Synthesizes one piece ahead of the current one and feeds `audio`, or the player without a
    /// live stream. While `hold` is set no piece starts; one being heard goes on.
    pub(super) fn advance(
        &mut self,
        audio: Option<&LiveAudioHandle>,
        hold: bool,
        language: Option<&'static str>,
        wake: &Wake,
    ) {
        for piece in [&mut self.current, &mut self.next].into_iter().flatten() {
            if !piece.receive() {
                // Never changes voice within a message: its text is on screen.
                self.queue.retain(|(id, _)| *id != piece.message);
            }
        }
        self.retire();
        if self.current.is_none() {
            self.current = self.next.take();
        }
        if self.next.is_none()
            && self.current.as_ref().is_none_or(|p| p.synthesis.is_none())
            && let Some(voice) = &self.voice
            && let Some((message, text)) = self.queue.pop_front()
        {
            let piece = Piece {
                message,
                pcm: Vec::new(),
                synthesis: Some(voice.synthesize(text, language, wake)),
                sent: 0,
            };
            let free = self.current.is_none();
            *(if free {
                &mut self.current
            } else {
                &mut self.next
            }) = Some(piece);
        }
        let begun = self.playing.is_some()
            || (!self.paused && self.current.as_ref().is_some_and(|p| p.sent > 0));
        if hold && !begun {
            return;
        }
        if !hold {
            self.paused = false;
        }
        match audio {
            Some(audio) => self.stream(audio),
            None => self.play(wake),
        }
    }

    /// Forgets the current piece once it was heard to its end.
    fn retire(&mut self) {
        let finished = match &self.playing {
            Some(playing) => !matches!(playing.done.try_recv(), Err(TryRecvError::Empty)),
            None => {
                self.current
                    .as_ref()
                    .is_some_and(|p| p.synthesis.is_none() && p.sent == p.pcm.len())
                    && self.ends.is_none_or(|ends| Instant::now() >= ends)
            }
        };
        if finished {
            self.playing = None;
            self.current = None;
        }
    }

    fn stream(&mut self, audio: &LiveAudioHandle) {
        let Some(piece) = &mut self.current else {
            return;
        };
        if piece.synthesis.is_some() && piece.sent == 0 && piece.pcm.len() < START {
            return;
        }
        let now = Instant::now();
        while piece.sent < piece.pcm.len() {
            let ends = self.ends.map_or(now, |ends| ends.max(now));
            if ends + CHUNK_TIME > now + AHEAD {
                break;
            }
            let end = piece.pcm.len().min(piece.sent + CHUNK);
            if !audio.play_pcm(piece.pcm[piece.sent..end].to_vec()) {
                break;
            }
            // Exact, so that a piece heard to its end is never started again.
            let time = Duration::from_secs((end - piece.sent) as u64) / (2 * OUTPUT_RATE);
            piece.sent = end;
            self.ends = Some(ends + time);
            self.heard = Some(piece.message.clone());
        }
    }

    fn play(&mut self, wake: &Wake) {
        let (None, Some(piece)) = (&self.playing, &self.current) else {
            return;
        };
        if piece.synthesis.is_some() {
            return;
        }
        let audio = playback::wav_audio(&piece.pcm, OUTPUT_RATE);
        self.playing = platform::speech::play_audio(audio, wake.clone()).ok();
        if self.playing.is_some() {
            self.heard = Some(piece.message.clone());
        } else {
            self.current = None;
        }
    }
}
