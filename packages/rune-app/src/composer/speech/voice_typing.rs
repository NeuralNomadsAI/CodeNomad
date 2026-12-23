//! Windows voice typing: a click on a microphone focuses its field, then sends Win+H.
//! Windows shows its own bar and types into the field: nothing is recorded or shown here.
use super::{
    Mode, VoiceHold, availability::system_engine, guard::DictationScope, unavailable_reason,
};
use crate::{
    State,
    platform::{self, speech::SystemDictation},
};
use rune::Tx;
use rune_theme_codenomad::composer::VoiceHoldEvent;

/// How long a click waits for its field's focus and for held modifiers to be released.
const WAIT_SECONDS: f64 = 2.0;
const RETRY: std::time::Duration = std::time::Duration::from_millis(30);

/// A click whose shortcut is still to be sent, for the field that asked.
#[derive(Default)]
pub(crate) struct Request {
    /// The first poll after the click: the focus it asked for is applied after that frame.
    seen: Option<(u64, f64)>,
}

pub(crate) enum Step {
    /// Poll again; `first` on the first one.
    Wait {
        first: bool,
    },
    Sent,
    /// The field or its window never had the focus: given up after waiting too long.
    Expired,
    /// Windows refused the input.
    Refused,
}

impl Request {
    /// Runs `focus` on the first poll, then sends Win+H once the field has the focus and `window`,
    /// when given, is in front.
    pub(crate) fn poll(
        &mut self,
        tx: &mut Tx,
        focused: bool,
        window: Option<isize>,
        focus: impl FnOnce(&mut Tx),
    ) -> Step {
        let first = self.seen.is_none();
        let (frame, since) = *self.seen.get_or_insert_with(|| {
            focus(tx);
            (tx.frame_id(), tx.clock())
        });
        if tx.clock() - since > WAIT_SECONDS {
            return Step::Expired;
        }
        if tx.frame_id() > frame && focused {
            match platform::speech::open_voice_typing(window) {
                Some(true) => return Step::Sent,
                Some(false) => return Step::Refused,
                None => {}
            }
        }
        tx.wake_after(RETRY);
        Step::Wait { first }
    }
}

/// Win+H toggles, so it is sent once per activation, on release.
pub(super) fn handle_hold(s: &mut State, event: VoiceHoldEvent) -> bool {
    match event {
        VoiceHoldEvent::PointerDown => arm(s, VoiceHold::Pointer),
        VoiceHoldEvent::KeyDown(key) => arm(s, VoiceHold::Key(key)),
        VoiceHoldEvent::PointerUp { cancelled: false } => release(s, VoiceHold::Pointer),
        VoiceHoldEvent::KeyUp(key) => release(s, VoiceHold::Key(key)),
        VoiceHoldEvent::PointerUp { cancelled: true }
        | VoiceHoldEvent::Blur
        | VoiceHoldEvent::Escape => s.composer.voice.hold.take().is_some(),
    }
}

pub(super) fn arm(s: &mut State, hold: VoiceHold) -> bool {
    // A shortcut's release can be lost, so only the microphone being down blocks a press.
    let held = s.composer.voice.hold;
    if held.is_some_and(|held| held != VoiceHold::Shortcut) || unavailable_reason(s).is_some() {
        return false;
    }
    s.composer.voice.hold = Some(hold);
    // One Win+H for a double click: the second would close what the first opened.
    s.composer.voice.typing = None;
    true
}

pub(super) fn release(s: &mut State, hold: VoiceHold) -> bool {
    if s.composer.voice.hold != Some(hold) {
        return false;
    }
    s.composer.voice.hold = None;
    // A reply being read aloud would be typed into the draft.
    crate::chat::speech::stop(s);
    s.composer.voice.set_error(None);
    s.composer.voice.typing = Some((DictationScope::capture(s), Request::default()));
    true
}

/// The composer's request. Returns whether the view has something to commit.
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some((scope, mut request)) = s.composer.voice.typing.take() else {
        return false;
    };
    if s.composer.voice.mode != Mode::Dictation
        || !scope.matches(&DictationScope::capture(s))
        || unavailable_reason(s).is_some()
        // Chosen since the click: Win+H is no longer wanted.
        || system_engine(s) != Some(SystemDictation::VoiceTyping)
    {
        return false;
    }
    let focus = |tx: &mut Tx| tx.focus("composer", false);
    match request.poll(tx, s.draft.focused, None, focus) {
        Step::Wait { first } => {
            s.composer.voice.typing = Some((scope, request));
            first
        }
        Step::Sent | Step::Expired => false,
        Step::Refused => {
            s.composer
                .voice
                .set_error(Some("promptInput.voiceInput.error.transcribe"));
            true
        }
    }
}
