//! Tap or hold, on the microphone and on its shortcut: a tap leaves dictation running until a
//! second press, a longer press stops it on release. Send stops it and sends the message.
use std::{cell::RefCell, rc::Rc, time::Duration};

use codenomad_client::runtime::Instant;
use rune::{Key, KeyEvent, PhysicalKeyCode, Tx};
use rune_theme_codenomad::composer::VoiceHoldEvent;

use super::{
    DictationState, Mode, VoiceHold,
    availability::system_engine,
    dictation::{finish_recording, start_recording},
    dictation_opens_settings, unavailable_reason, voice_typing,
};
use crate::{State, platform::speech::SystemDictation};

/// A press released sooner is a tap.
pub(super) const TAP: Duration = Duration::from_millis(300);

/// The key that went down with the shortcut, to know its release whatever modifiers remain.
pub(super) struct ShortcutKey {
    physical: Option<PhysicalKeyCode>,
    key: Key,
}

impl ShortcutKey {
    fn matches(&self, event: &KeyEvent, physical: Option<PhysicalKeyCode>) -> bool {
        // Without a physical key, a release after its modifiers can report text for a command.
        match (self.physical, physical) {
            (Some(down), Some(up)) => down == up,
            _ => match (&self.key, &event.key) {
                (Key::Command(a), Key::Command(b)) => a.eq_ignore_ascii_case(b),
                (Key::Text(a), Key::Text(b)) => a.eq_ignore_ascii_case(b),
                (Key::Command(c), Key::Text(text)) | (Key::Text(text), Key::Command(c)) => {
                    let mut buf = [0u8; 4];
                    c.encode_utf8(&mut buf).eq_ignore_ascii_case(text)
                }
                _ => self.key == event.key,
            },
        }
    }
}

/// Whether the microphone itself is down. A shortcut's release can be lost (a browser keeps it
/// while Cmd is down), so a held shortcut never blocks another press.
fn button_down(s: &State) -> bool {
    matches!(
        s.composer.voice.hold,
        Some(VoiceHold::Pointer | VoiceHold::Key(_))
    )
}

/// Starts dictation; on a running one this is the second press, which stops it on release.
fn press(s: &mut State, hold: VoiceHold) -> bool {
    if button_down(s) {
        return false;
    }
    if s.composer.voice.is_recording() {
        s.composer.voice.pressed_at = None;
    } else {
        let now = Instant::now();
        if !start_recording(s) {
            return false;
        }
        s.composer.voice.pressed_at = Some(now);
    }
    s.composer.voice.hold = Some(hold);
    true
}

fn release(s: &mut State, hold: VoiceHold) -> bool {
    if s.composer.voice.hold != Some(hold) {
        return false;
    }
    s.composer.voice.hold = None;
    if !s.composer.voice.is_recording() {
        return false;
    }
    let pressed_at = s.composer.voice.pressed_at.take();
    if pressed_at.is_none_or(|at| at.elapsed() >= TAP) {
        finish_recording(s);
    }
    true
}

/// A press leaving before its release: one that started the recording takes it along.
fn abandon(s: &mut State) {
    s.composer.voice.hold = None;
    if s.composer.voice.pressed_at.take().is_some() {
        s.composer.voice.cancel_dictation();
    }
}

pub(super) fn handle_hold(
    s: &mut State,
    event: VoiceHoldEvent,
    bound: &RefCell<Option<Rc<()>>>,
    recording_button: bool,
) -> bool {
    if !recording_button && !s.composer.voice.is_recording() {
        let typing = system_engine(s) == Some(SystemDictation::VoiceTyping);
        // The engine may change while the button is down: that press still ends here.
        let pressed = button_down(s) && s.composer.voice.dictation_occurrence().is_none();
        if typing || pressed {
            let handled = voice_typing::handle_hold(s, event);
            if !typing {
                s.composer.voice.typing = None;
            }
            return handled;
        }
    }
    let matches_bound = |s: &State| {
        bound
            .borrow()
            .as_ref()
            .is_some_and(|occ| s.composer.voice.is_dictation_occurrence(occ))
    };
    match event {
        VoiceHoldEvent::PointerDown | VoiceHoldEvent::KeyDown(_) => {
            // The button acts on the state it was drawn for, and a recording one on its own.
            if recording_button != s.composer.voice.is_recording()
                || (recording_button && !matches_bound(s))
            {
                return false;
            }
            let hold = match event {
                VoiceHoldEvent::KeyDown(key) => VoiceHold::Key(key),
                _ => VoiceHold::Pointer,
            };
            if !press(s, hold) {
                return false;
            }
            *bound.borrow_mut() = s.composer.voice.dictation_occurrence();
            true
        }
        VoiceHoldEvent::PointerUp { cancelled } => {
            if !matches_bound(s) || s.composer.voice.hold != Some(VoiceHold::Pointer) {
                return false;
            }
            if cancelled {
                abandon(s);
                true
            } else {
                release(s, VoiceHold::Pointer)
            }
        }
        VoiceHoldEvent::KeyUp(key) => matches_bound(s) && release(s, VoiceHold::Key(key)),
        VoiceHoldEvent::Blur => {
            // Losing the focus never ends a dictation left running.
            if !matches_bound(s) || !matches!(s.composer.voice.hold, Some(VoiceHold::Key(_))) {
                return false;
            }
            abandon(s);
            true
        }
        VoiceHoldEvent::Escape => {
            if matches_bound(s) && s.composer.voice.is_recording() {
                s.composer.voice.cancel_dictation();
                return true;
            }
            false
        }
    }
}

/// The dictation shortcut went down. It works as the microphone does, except that a second press
/// stops at once, since its release can be lost.
pub(crate) fn shortcut_pressed(s: &mut State, event: &KeyEvent, tx: &mut Tx) {
    if s.composer.voice.is_recording() {
        s.composer.voice.hold = None;
        finish_recording(s);
        return;
    }
    if s.composer.voice.is_transcribing() || s.composer.voice.mode == Mode::Conversation {
        return;
    }
    let reason = unavailable_reason(s);
    // The mode changes only where dictation can start, or be set up.
    if reason.is_some_and(|reason| !dictation_opens_settings(reason)) {
        return;
    }
    s.composer.voice.mode = Mode::Dictation;
    if reason.is_some() {
        crate::settings::open_voice(s);
        return;
    }
    let key = ShortcutKey {
        physical: tx.physical_key(),
        key: event.key.clone(),
    };
    let started = if system_engine(s) == Some(SystemDictation::VoiceTyping) {
        voice_typing::arm(s, VoiceHold::Shortcut)
    } else {
        press(s, VoiceHold::Shortcut)
    };
    if started {
        s.composer.voice.shortcut = Some(key);
        // Send and Escape then reach the dictation.
        tx.focus("composer", false);
    }
}

pub(crate) fn shortcut_held(s: &State) -> bool {
    s.composer.voice.hold == Some(VoiceHold::Shortcut)
}

pub(crate) fn shortcut_released(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let physical = tx.physical_key();
    if s.composer.voice.hold != Some(VoiceHold::Shortcut)
        || !s
            .composer
            .voice
            .shortcut
            .as_ref()
            .is_some_and(|key| key.matches(event, physical))
    {
        return false;
    }
    // Send may have ended the recording with the shortcut still down: only the hold is left.
    if s.composer.voice.dictation_occurrence().is_some() {
        return release(s, VoiceHold::Shortcut);
    }
    let handled = voice_typing::release(s, VoiceHold::Shortcut);
    if system_engine(s) != Some(SystemDictation::VoiceTyping) {
        s.composer.voice.typing = None;
    }
    handled
}

/// Whether Send belongs to the dictation: it is listening or transcribing into a composer that
/// takes words.
pub(crate) fn awaits_words(s: &State) -> bool {
    s.composer.voice.mode == Mode::Dictation
        && (s.composer.voice.is_recording() || s.composer.voice.is_transcribing())
        && super::super::can_insert_text(s)
}

/// Send while dictating: stops, and the message goes once the words are in the draft.
pub(crate) fn send_after_words(s: &mut State, alternate: bool) -> bool {
    if !awaits_words(s) {
        return false;
    }
    if let DictationState::Recording { send, .. } = &mut s.composer.voice.dictation {
        send.get_or_insert(alternate);
        finish_recording(s);
    } else if let DictationState::Transcribing(pending) = &mut s.composer.voice.dictation {
        pending.send.get_or_insert(alternate);
    }
    true
}

#[cfg(test)]
mod shortcut_match_tests {
    use super::ShortcutKey;
    use rune::{Key, KeyEvent, Mods, PhysicalKeyCode};

    fn ev(key: Key) -> KeyEvent {
        KeyEvent {
            key,
            mods: Mods::default(),
        }
    }

    #[test]
    fn matches_ignores_ascii_case_without_folding_non_ascii_and_prefers_physical_key() {
        let cmd_a = ShortcutKey {
            physical: None,
            key: Key::Command('A'),
        };
        assert!(cmd_a.matches(&ev(Key::Command('a')), None));
        assert!(cmd_a.matches(&ev(Key::Text("a".into())), None));
        assert!(!cmd_a.matches(&ev(Key::Text("ab".into())), None));

        let text_m = ShortcutKey {
            physical: None,
            key: Key::Text("M".into()),
        };
        assert!(text_m.matches(&ev(Key::Text("m".into())), None));
        assert!(text_m.matches(&ev(Key::Command('m')), None));

        let cmd_e_acute = ShortcutKey {
            physical: None,
            key: Key::Command('é'),
        };
        assert!(cmd_e_acute.matches(&ev(Key::Text("é".into())), None));
        assert!(!cmd_e_acute.matches(&ev(Key::Text("É".into())), None));

        let escape = ShortcutKey {
            physical: None,
            key: Key::Escape,
        };
        assert!(escape.matches(&ev(Key::Escape), None));
        assert!(!escape.matches(&ev(Key::Enter), None));

        let phys = ShortcutKey {
            physical: Some(PhysicalKeyCode::KeyA),
            key: Key::Command('a'),
        };
        assert!(phys.matches(&ev(Key::Text("q".into())), Some(PhysicalKeyCode::KeyA)));
        assert!(!phys.matches(&ev(Key::Command('a')), Some(PhysicalKeyCode::KeyB)));
    }
}
