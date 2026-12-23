//! Windows' installed voices, through `Windows.Media.SpeechSynthesis`.
use std::{
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use windows_media::{
    Media::SpeechSynthesis::{SpeechSynthesizer, VoiceInformation},
    Storage::Streams::DataReader,
    core::{HSTRING, Result},
};

use super::Spoken;
use crate::platform::speech::wav;

/// A synthesis that takes longer is given up.
const LIMIT: Duration = Duration::from_secs(30);

pub(super) fn available() -> bool {
    // Asking is slow: a voice installed later shows after a restart.
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        SpeechSynthesizer::AllVoices()
            .and_then(|voices| voices.Size())
            .is_ok_and(|count| count > 0)
    })
}

pub(super) fn synthesize(
    text: &str,
    language: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Option<Spoken> {
    let synthesizer = SpeechSynthesizer::new().ok()?;
    // Without a voice of that language, the system's own reads.
    if let Some(voice) = language.and_then(voice) {
        synthesizer.SetVoice(&voice).ok()?;
    }
    let bytes = read(&synthesizer, text, cancelled).ok()??;
    let wav = wav::parse_pcm16_wav(&bytes)?;
    (wav.channels == 1).then_some(Spoken {
        sample_rate: wav.sample_rate,
        pcm: wav.pcm,
    })
}

/// The installed voice of the language: of the exact tag first, then the system's default.
fn voice(language: &str) -> Option<VoiceInformation> {
    let primary = |tag: &str| {
        tag.split('-')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    SpeechSynthesizer::DefaultVoice()
        .into_iter()
        .chain(SpeechSynthesizer::AllVoices().ok()?)
        .filter_map(|voice| Some((voice.Language().ok()?.to_string_lossy(), voice)))
        .filter(|(tag, _)| primary(tag) == primary(language))
        .min_by_key(|(tag, _)| !tag.eq_ignore_ascii_case(language))
        .map(|(_, voice)| voice)
}

/// The WAV file of `text`, `None` once cancelled or late.
fn read(
    synthesizer: &SpeechSynthesizer,
    text: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Vec<u8>>> {
    let operation = synthesizer.SynthesizeTextToStreamAsync(&HSTRING::from(text))?;
    let started = Instant::now();
    // 0 is `AsyncStatus::Started`, a type `windows` does not re-export.
    while operation.Status()?.0 == 0 {
        if cancelled() || started.elapsed() > LIMIT {
            operation.Cancel()?;
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(20));
    }
    let stream = operation.GetResults()?;
    let reader = DataReader::CreateDataReader(&stream)?;
    let size = u32::try_from(stream.Size()?).unwrap_or(u32::MAX);
    let mut bytes = vec![0; reader.LoadAsync(size)?.join()? as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(Some(bytes))
}
