//! Turns recorded speech into text with a chosen engine, for dictation and Direct.

use codenomad_client::{
    Receiver,
    speech::{SpeechApiError, TranscribeAudioRequest, transcribe_audio},
};

use crate::{
    backend::Backend,
    platform::{
        self,
        speech::{RecordedAudio, recorded, wav},
    },
};

const FAILED: &str = "promptInput.voiceInput.error.transcribe";

pub(crate) enum Transcriber {
    Hex,
    Server(Backend),
    /// The device's own recognizer, in this language.
    Device(Option<&'static str>),
}

impl Transcriber {
    /// `None` when cancelled; an error is a catalogue key.
    pub(crate) async fn transcribe(
        self,
        audio: RecordedAudio,
        cancelled: &Receiver<()>,
    ) -> Option<Result<String, &'static str>> {
        match self {
            Self::Hex => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    match platform::speech::hex::transcribe_wav(audio.bytes, cancelled).await {
                        Ok(text) => Some(Ok(text)),
                        Err(platform::speech::hex::HexError::Cancelled) => None,
                        Err(_) => Some(Err(FAILED)),
                    }
                }
                #[cfg(target_arch = "wasm32")]
                {
                    Some(Err(FAILED))
                }
            }
            Self::Device(language) => {
                let words = async {
                    let wav = wav::parse_pcm16_wav(&audio.bytes)?;
                    recorded::recognize_pcm(wav.pcm, wav.sample_rate, language).await
                };
                let words = platform::reads::cancellable(cancelled, words).await?;
                Some(words.ok_or(FAILED))
            }
            Self::Server(backend) => {
                // Re-verify fresh desktop choice.json right before uploading audio to the cloud API.
                if !platform::speech::authorize_api_upload() {
                    return Some(Err(FAILED));
                }
                let request = TranscribeAudioRequest {
                    audio: audio.bytes,
                    mime_type: audio.mime_type,
                    filename: Some(audio.filename),
                    language: None,
                    prompt: None,
                };
                let upload = transcribe_audio(&backend, request);
                Some(
                    match platform::reads::cancellable(cancelled, upload).await? {
                        Ok(response) => Ok(response.text),
                        Err(SpeechApiError::NotConfigured | SpeechApiError::Unsupported) => {
                            Err("voice.command.setupDictation")
                        }
                        Err(_) => Err(FAILED),
                    },
                )
            }
        }
    }
}
