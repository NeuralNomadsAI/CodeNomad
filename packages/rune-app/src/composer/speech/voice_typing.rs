//! Windows voice typing: a click on the microphone focuses the composer, then sends Win+H.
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

/// Time for the focus asked at the click to be applied.
const SETTLE_SECONDS: f64 = 0.1;
/// How long the field's focus and the release of held modifiers are waited for.
const WAIT_SECONDS: f64 = 2.0;
const RETRY: std::time::Duration = std::time::Duration::from_millis(30);

/// A click whose shortcut is still to be sent.
pub(super) struct Request {
    scope: DictationScope,
    /// When the first poll after the click tried.
    since: Option<f64>,
}

/// Where voice typing's shortcut stands after a try.
pub(crate) enum Shortcut {
    /// Another try is scheduled.
    Waiting,
    /// What the system answered: `false` when it could not send.
    Sent(bool),
    GaveUp,
}

/// One try at Win+H, for every microphone that opens voice typing. It leaves once the focus had
/// time to be applied, when the caller is `ready` and no modifier is held, which `send` answers
/// with `None`. Timed, not counted in frames: a retry is a poll outside any frame.
pub(crate) fn try_shortcut(
    since: &mut Option<f64>,
    tx: &mut Tx,
    ready: bool,
    send: impl FnOnce() -> Option<bool>,
) -> Shortcut {
    let waited = tx.clock() - *since.get_or_insert(tx.clock());
    if waited > WAIT_SECONDS {
        return Shortcut::GaveUp;
    }
    if ready
        && waited >= SETTLE_SECONDS
        && let Some(sent) = send()
    {
        return Shortcut::Sent(sent);
    }
    tx.wake_after(RETRY);
    Shortcut::Waiting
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
    s.composer.voice.typing = Some(Request {
        scope: DictationScope::capture(s),
        since: None,
    });
    true
}

/// Returns whether the view has something to commit.
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut request) = s.composer.voice.typing.take() else {
        return false;
    };
    if s.composer.voice.mode != Mode::Dictation
        || !request.scope.matches(&DictationScope::capture(s))
        || unavailable_reason(s).is_some()
        // Chosen since the click: Win+H is no longer wanted.
        || system_engine(s) != Some(SystemDictation::VoiceTyping)
    {
        return false;
    }
    let first = request.since.is_none();
    if first {
        tx.focus("composer", false);
    }
    let send = platform::speech::open_voice_typing;
    match try_shortcut(&mut request.since, tx, s.draft.focused, send) {
        Shortcut::Waiting => {
            s.composer.voice.typing = Some(request);
            first
        }
        Shortcut::Sent(false) => {
            s.composer
                .voice
                .set_error(Some("promptInput.voiceInput.error.transcribe"));
            true
        }
        Shortcut::Sent(true) | Shortcut::GaveUp => false,
    }
}
