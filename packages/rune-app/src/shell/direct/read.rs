//! Reads the agent's messages aloud through the microphone's live stream, whose echo
//! cancellation keeps the reading out of the microphone.

use std::{collections::VecDeque, time::Duration};

use codenomad_client::{
    Receiver, Sender, TryRecvError, Wake, bounded,
    direct::DirectMessage,
    runtime::Instant,
    settings::speech::{
        SpeechCapabilities, SpeechPlaybackMode, SpeechPlaybackSupport, SpeechTtsFormat,
        speech_playback_support,
    },
};

use crate::{
    backend::Backend,
    platform::{
        self,
        speech::{live_audio::LiveAudioHandle, playback, system_voice, wav},
    },
};

pub(super) const OUTPUT_RATE: u32 = 24_000;
/// 200 ms of output.
const CHUNK: usize = 9_600;
const CHUNK_TIME: Duration = Duration::from_millis(200);
/// The device's queue is bounded.
const AHEAD: Duration = Duration::from_secs(1);
/// The speaker finishes later than the audio handed to it.
const TAIL: Duration = Duration::from_millis(300);
const PIECE_CHARS: usize = 300;

pub(super) enum Voice {
    Server(Backend),
    System,
}

struct Synthesis {
    message: String,
    _cancel: Sender<()>,
    pcm: Receiver<Option<Vec<u8>>>,
}

#[derive(Default)]
pub(super) struct Reading {
    pub(super) voice: Option<Voice>,
    /// Pieces still to synthesize, each with its message.
    pub(super) queue: VecDeque<(String, String)>,
    synthesis: Option<Synthesis>,
    /// The piece synthesized while `pcm` plays.
    next: Vec<u8>,
    /// Audio not handed to the device yet.
    pub(super) pcm: Vec<u8>,
    /// When the audio handed to the device has been played.
    pub(super) ends: Option<Instant>,
}

impl Voice {
    /// The server's voice when it has one, else the device's.
    pub(super) fn choose(backend: &Backend, caps: Option<&SpeechCapabilities>) -> Option<Self> {
        let server = caps.is_some_and(|caps| {
            caps.available
                && caps.supports_tts
                && caps.tts_configured
                && speech_playback_support(SpeechPlaybackMode::Buffered, SpeechTtsFormat::Wav, caps)
                    == SpeechPlaybackSupport::Available
        });
        if server {
            Some(Self::Server(backend.clone()))
        } else {
            system_voice::available().then_some(Self::System)
        }
    }

    fn synthesize(
        &self,
        message: String,
        text: String,
        language: Option<&'static str>,
        wake: &Wake,
    ) -> Synthesis {
        let (cancel, cancelled) = bounded(1);
        let (done, pcm) = bounded(1);
        let wake = wake.clone();
        match self {
            Self::Server(backend) => {
                let (request, replies) = playback::synthesize(
                    backend.clone(),
                    text,
                    SpeechTtsFormat::Wav,
                    SpeechPlaybackMode::Buffered,
                    wake.clone(),
                );
                platform::spawn(async move {
                    let reply = platform::reads::cancellable(&cancelled, replies.recv()).await;
                    drop(request);
                    let Some(reply) = reply else {
                        return;
                    };
                    let audio = reply.ok().and_then(Result::ok).and_then(server_pcm);
                    let _ = done.send(audio).await;
                    wake();
                });
            }
            Self::System => platform::spawn(async move {
                let speech = system_voice::synthesize(&text, language);
                let Some(spoken) = platform::reads::cancellable(&cancelled, speech).await else {
                    return;
                };
                let audio = spoken.map(|spoken| {
                    wav::resample_mono(&spoken.pcm, 1, spoken.sample_rate, OUTPUT_RATE)
                });
                let _ = done.send(audio).await;
                wake();
            }),
        }
        Synthesis {
            message,
            _cancel: cancel,
            pcm,
        }
    }
}

fn server_pcm(audio: playback::Audio) -> Option<Vec<u8>> {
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
        let mut text = message.text.clone();
        for choice in &message.choices {
            text.push('\n');
            text.push_str(&choice.label);
        }
        self.queue
            .extend(pieces(&text).map(|piece| (message.id.clone(), piece.to_owned())));
    }

    /// The speaker still plays, and the microphone may hear it.
    pub(super) fn audible(&self) -> bool {
        self.ends.is_some_and(|ends| Instant::now() < ends + TAIL)
    }

    pub(super) fn pending(&self) -> bool {
        self.audible()
            || self.synthesis.is_some()
            || !self.queue.is_empty()
            || !self.pcm.is_empty()
            || !self.next.is_empty()
    }

    /// Stops playing and drops everything left to read.
    pub(super) fn stop(&mut self, audio: &LiveAudioHandle) {
        audio.flush_playback();
        *self = Self {
            voice: self.voice.take(),
            ..Self::default()
        };
    }

    /// Synthesizes one piece ahead of the playing one and feeds the device.
    pub(super) fn advance(
        &mut self,
        audio: &LiveAudioHandle,
        language: Option<&'static str>,
        wake: &Wake,
    ) {
        if let Some(synthesis) = &self.synthesis {
            let result = synthesis.pcm.try_recv();
            if !matches!(result, Err(TryRecvError::Empty)) {
                match result.ok().flatten() {
                    Some(pcm) => self.next = pcm,
                    // Never changes voice within a message: its text is on screen.
                    None => self.queue.retain(|(id, _)| *id != synthesis.message),
                }
                self.synthesis = None;
            }
        }
        if self.pcm.is_empty() {
            std::mem::swap(&mut self.pcm, &mut self.next);
        }
        if self.synthesis.is_none()
            && self.next.is_empty()
            && let Some(voice) = &self.voice
            && let Some((message, text)) = self.queue.pop_front()
        {
            self.synthesis = Some(voice.synthesize(message, text, language, wake));
        }
        let now = Instant::now();
        while !self.pcm.is_empty() {
            let ends = self.ends.map_or(now, |ends| ends.max(now));
            if ends + CHUNK_TIME > now + AHEAD {
                break;
            }
            let len = self.pcm.len().min(CHUNK);
            if !audio.play_pcm(self.pcm[..len].to_vec()) {
                break;
            }
            self.pcm.drain(..len);
            self.ends = Some(ends + CHUNK_TIME);
        }
    }
}
