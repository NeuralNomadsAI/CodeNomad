use super::{Action, bar_height, icons};
use crate::{icon_button::IconButton, layout, tokens};
use rune::{El, Tx};
use std::rc::Rc;

fn disabled_opacity() -> f32 {
    tokens(layout::dark())
        .metric("actionMenuDisabled", "opacity")
        .px()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceButtonState {
    #[default]
    Idle,
    Recording,
    Transcribing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceHoldKey {
    Space,
    Enter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceHoldEvent {
    PointerDown,
    PointerUp { cancelled: bool },
    KeyDown(VoiceHoldKey),
    KeyUp(VoiceHoldKey),
    Blur,
    Escape,
}

pub enum VoiceButtonAction<S> {
    Disabled,
    Press(Action<S>),
    Hold(Rc<dyn Fn(&mut S, VoiceHoldEvent, &mut Tx) -> bool>),
}

fn voice_hold_key(key: &rune::Key) -> Option<VoiceHoldKey> {
    match key {
        rune::Key::Enter => Some(VoiceHoldKey::Enter),
        rune::Key::Text(ch) if ch == " " => Some(VoiceHoldKey::Space),
        _ => None,
    }
}

/// Square microphone button matching Solid `.prompt-input-footer .voice-button` (28×28, flush).
pub fn voice_button<S: 'static>(
    label: &str,
    help: String,
    state: VoiceButtonState,
    action: VoiceButtonAction<S>,
) -> El {
    let disabled = matches!(action, VoiceButtonAction::Disabled);
    let recording = state == VoiceButtonState::Recording;
    let transcribing = state == VoiceButtonState::Transcribing;
    let mut builder = if recording {
        IconButton::<S>::toggle(&icons::MIC, label, true).neutral_treatment()
    } else {
        IconButton::action(&icons::MIC, label)
    }
    .key("composer-voice")
    .help(help)
    .size(bar_height())
    .icon_size(15.0)
    .disabled(disabled)
    .focusable_when_disabled(!recording)
    .disabled_opacity(disabled_opacity());
    if transcribing {
        builder = builder.custom_glyph(
            crate::loading::LoadingIndicator::spinner()
                .size(crate::loading::LoaderSize::Control)
                .key("composer-voice-spinner")
                .build(),
        );
    }
    let mut button = if recording {
        let dark = layout::dark();
        let t = tokens(dark);
        builder.build_filled(
            t.color("status-error-bg"),
            rune::Color::TRANSPARENT,
            t.color("status-error-fg"),
            (1.0, crate::kit(dark).c.border_focus),
        )
    } else {
        builder.flush_plate().build().motion(rune::Spring::NONE)
    }
    .aria_disabled(disabled);
    match action {
        VoiceButtonAction::Disabled => {}
        VoiceButtonAction::Press(press) => {
            let click = press.clone();
            let key = press;
            button = button
                .on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx))
                .on_key(move |s, event, tx| {
                    if event.mods != rune::Mods::default() {
                        return false;
                    }
                    let activate = voice_hold_key(&event.key).is_some()
                        || (transcribing && event.key == rune::Key::Escape);
                    if activate {
                        if !tx.key_repeat() {
                            key(s, tx);
                        }
                        return true;
                    }
                    false
                });
        }
        VoiceButtonAction::Hold(on_event) => {
            let on_drag = on_event.clone();
            let on_key = on_event.clone();
            let on_key_up = on_event.clone();
            let on_blur = on_event.clone();
            let on_focus_lost = on_event;
            button = button
                .preserve_focus_on_press(!layout::touch_controls())
                .touch_drags_at_once()
                .on_drag(move |s, drag, tx| match drag.phase {
                    rune::Phase::Down => {
                        on_drag(s, VoiceHoldEvent::PointerDown, tx);
                    }
                    rune::Phase::Move => {}
                    rune::Phase::Up => {
                        on_drag(
                            s,
                            VoiceHoldEvent::PointerUp {
                                cancelled: drag.cancelled(),
                            },
                            tx,
                        );
                    }
                })
                .on_key(move |s, event, tx| {
                    if event.mods != rune::Mods::default() {
                        return false;
                    }
                    if let Some(key) = voice_hold_key(&event.key) {
                        if !tx.key_repeat() {
                            on_key(s, VoiceHoldEvent::KeyDown(key), tx);
                        }
                        return true;
                    }
                    if event.key == rune::Key::Escape {
                        if tx.key_repeat() {
                            return false;
                        }
                        return on_key(s, VoiceHoldEvent::Escape, tx);
                    }
                    false
                })
                .on_key_up(move |s, event, tx| {
                    let Some(key) = voice_hold_key(&event.key) else {
                        return false;
                    };
                    on_key_up(s, VoiceHoldEvent::KeyUp(key), tx)
                })
                .on_focus_change(move |s, focused, tx| {
                    if !focused {
                        on_blur(s, VoiceHoldEvent::Blur, tx);
                    }
                })
                .on_focus_lost(move |s, tx| {
                    on_focus_lost(s, VoiceHoldEvent::Blur, tx);
                });
        }
    }
    button
}
