//! The words heard so far, shown above the editor until the dictation's own text arrives.
use std::rc::Rc;

use codenomad_client::{Receiver, Wake};
use rune::El;
use rune_theme_codenomad::composer as theme_composer;

use crate::{
    State,
    platform::speech::{CaptureEvent, Tail},
};

#[derive(Default)]
pub(super) struct Partial {
    /// The dictation the words belong to: no other one shows them.
    occurrence: Option<Rc<()>>,
    words: String,
    /// Words heard while it records, by Hex or by the live transcription; dropping it ends Hex's.
    local: Option<Receiver<CaptureEvent>>,
}

impl Partial {
    /// Starts transcribing on this computer what `tail` reads of the recording.
    pub(super) fn local(tail: Tail, wake: Wake) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::platform::{self, speech::hex::preview};
            let (events, local) = codenomad_client::bounded(1);
            platform::spawn(preview::follow(tail, events, wake));
            Self::reading(local)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (tail, wake);
            Self::default()
        }
    }

    pub(super) fn reading(words: Receiver<CaptureEvent>) -> Self {
        Self {
            local: Some(words),
            ..Self::default()
        }
    }

    /// The next words heard while it records.
    pub(super) fn next_local(&self) -> Option<String> {
        match self.local.as_ref()?.try_recv() {
            Ok(CaptureEvent::Partial(words)) => Some(words),
            _ => None,
        }
    }

    /// Replaces the words of the dictation `occurrence`.
    pub(super) fn hear(&mut self, occurrence: &Rc<()>, words: &str) {
        self.occurrence = Some(occurrence.clone());
        self.words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    }

    /// The recording is over: what was heard stays until the dictation ends.
    pub(super) fn stop_local(&mut self) {
        self.local = None;
    }

    /// What was heard of the dictation `occurrence`.
    pub(super) fn of(&self, occurrence: &Rc<()>) -> Option<&str> {
        let owned = self
            .occurrence
            .as_ref()
            .is_some_and(|owner| Rc::ptr_eq(owner, occurrence));
        (owned && !self.words.is_empty()).then_some(self.words.as_str())
    }
}

pub(crate) fn heard_line(s: &State) -> Option<El> {
    let current = s.composer.voice.dictation_occurrence()?;
    let words = s.composer.voice.partial.of(&current)?;
    Some(theme_composer::dictation_heard(words))
}
