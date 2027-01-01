use std::rc::Rc;

use rune::El;
use rune_theme_codenomad::{
    action_menu::{self, Item},
    catalogue, composer as theme_composer,
};

use super::{
    Mode, dictation_opens_settings, discard_recovered_transcript_for, gesture::handle_hold,
    guard::DictationScope, insert_recovered_transcript_for, select_mode, unavailable_reason,
};
use crate::{State, screen, strings::t};

fn hold_action(
    scope: &Rc<()>,
    recording: Option<Rc<()>>,
) -> theme_composer::VoiceButtonAction<State> {
    let scope = scope.clone();
    let recording_button = recording.is_some();
    let bound = std::cell::RefCell::new(recording);
    theme_composer::VoiceButtonAction::Hold(Rc::new(move |s, event, tx| {
        if !s.current_scope(&scope) {
            return false;
        }
        let handled = crate::strings::with_locale(crate::settings::app_locale(s), || {
            handle_hold(s, event, &bound, recording_button)
        });
        // A click that leaves dictation running gives the editor the keyboard, for Send and
        // Escape. Touch would raise the on-screen keyboard; a keyboard tap stays on the button.
        if handled {
            if s.shell.touch()
                && s.draft.focused
                && matches!(
                    event,
                    theme_composer::VoiceHoldEvent::PointerDown
                        | theme_composer::VoiceHoldEvent::PointerUp { cancelled: false }
                )
            {
                rune_theme_codenomad::layout::clear_focus(tx);
            } else if matches!(
                event,
                theme_composer::VoiceHoldEvent::PointerUp { cancelled: false }
            ) && s.composer.voice.is_recording()
                && !s.shell.touch()
            {
                tx.focus("composer", false);
            }
        }
        handled
    }))
}

pub(crate) fn button(s: &State) -> El {
    let locale = crate::strings::locale();
    if s.composer.voice.is_recording() {
        let label = t("promptInput.voiceInput.stop.title");
        return theme_composer::voice_button(
            label,
            label.to_owned(),
            theme_composer::VoiceButtonState::Recording,
            hold_action(&s.input_scope, s.composer.voice.dictation_occurrence()),
        );
    }
    if let Some(occ) = s.composer.voice.dictation_occurrence()
        && s.composer.voice.is_transcribing()
    {
        let label = t("promptInput.voiceInput.transcribing.title");
        let help = format!("{label} · {}", t("alertDialog.actions.cancel"));
        return theme_composer::voice_button(
            label,
            help,
            theme_composer::VoiceButtonState::Transcribing,
            theme_composer::VoiceButtonAction::Press(Rc::new(screen::action_tx(
                &s.input_scope,
                move |s, _| {
                    s.composer.voice.cancel_dictation_for(&occ);
                },
            ))),
        );
    }

    let label = t("promptInput.voiceInput.dictate");
    if let Some(reason_key) = unavailable_reason(s) {
        let reason = t(reason_key);
        let help = catalogue::format(
            locale,
            "voice.command.unavailable",
            &[("action", label), ("reason", reason)],
        );
        if dictation_opens_settings(reason_key) {
            return theme_composer::voice_button(
                label,
                help,
                theme_composer::VoiceButtonState::Idle,
                theme_composer::VoiceButtonAction::Press(Rc::new(screen::action_tx(
                    &s.input_scope,
                    |s, _| crate::settings::open_voice(s),
                ))),
            );
        }
        return theme_composer::voice_button(
            label,
            help,
            theme_composer::VoiceButtonState::Idle,
            theme_composer::VoiceButtonAction::<State>::Disabled,
        );
    }

    let help = s
        .composer
        .voice
        .error_key
        .map(|k| t(k).to_owned())
        .unwrap_or_else(|| t("promptInput.voiceInput.start.title").to_owned());
    theme_composer::voice_button(
        label,
        help,
        theme_composer::VoiceButtonState::Idle,
        hold_action(&s.input_scope, None),
    )
}

pub(crate) fn recovery_banner(s: &State) -> Option<El> {
    let current = DictationScope::capture(s);
    let saved = s
        .composer
        .voice
        .recovered
        .as_ref()
        .filter(|saved| saved.scope.matches(&current) && !saved.text.is_empty())?;
    let preview: String = saved.text.chars().take(200).collect();
    let can_insert = super::super::can_insert_text(s);
    let insert_help = (!can_insert).then(|| t("voice.command.composerUnavailable"));
    let insert_occ = Rc::clone(&saved.occurrence);
    let discard_occ = Rc::clone(&saved.occurrence);
    Some(theme_composer::dictation_recovery_banner(
        t("promptInput.voiceInput.recovery.saved"),
        &preview,
        t("promptInput.voiceInput.recovery.insert"),
        insert_help,
        can_insert,
        t("promptInput.voiceInput.recovery.discard"),
        screen::action_tx(&s.input_scope, move |s, tx| {
            insert_recovered_transcript_for(s, tx, Some(&insert_occ));
        }),
        screen::action_tx(&s.input_scope, move |s, tx| {
            discard_recovered_transcript_for(s, tx, Some(&discard_occ));
        }),
    ))
}

pub(crate) fn error_notice(s: &State) -> Option<El> {
    if s.composer.voice.mode != Mode::Dictation {
        return None;
    }
    let error_key = s.composer.voice.error_key?;
    let occ = Rc::clone(&s.composer.voice.error_occurrence);
    Some(theme_composer::dismissible_notice_slot(
        "composer-voice-error-slot",
        rune_theme_codenomad::feedback::inline_error(t(error_key)).key("composer-voice-error"),
        "composer-voice-error-dismiss",
        t("toolCall.question.actions.dismiss"),
        screen::action_tx(&s.input_scope, move |s, tx| {
            if s.composer.voice.clear_error_for(&occ) {
                if s.shell.touch() {
                    rune_theme_codenomad::layout::clear_focus(tx);
                } else {
                    tx.focus("composer", tx.focus_visible());
                }
            }
        }),
    ))
}

pub(crate) fn mode_items(s: &State) -> Vec<Rc<Item<State>>> {
    let active_mode = s.composer.voice.mode;
    let dictation_unavail = (!s.composer.voice.is_recording()
        && !s.composer.voice.is_transcribing())
    .then(|| unavailable_reason(s))
    .flatten();
    let conversation_unavail = (!super::super::live_voice::is_conversation_running(s))
        .then(|| super::super::live_voice::conversation_unavailable_reason(s))
        .flatten();
    let needs_settings = dictation_unavail.is_some_and(dictation_opens_settings)
        || conversation_unavail.is_some_and(|(_, opens_settings)| opens_settings);

    let mut items = Vec::with_capacity(if needs_settings { 3 } else { 2 });
    for (mode, id, label, reason_key) in [
        (
            Mode::Dictation,
            "voice",
            "voice.command.dictation",
            dictation_unavail,
        ),
        (
            Mode::Conversation,
            "conversation",
            "voice.command.conversation",
            conversation_unavail.map(|(k, _)| k),
        ),
    ] {
        let checked = active_mode == mode;
        let icon = if checked {
            &theme_composer::icons::CHECK_SQUARE
        } else {
            &theme_composer::icons::SQUARE
        };
        let mut item = Item::new(
            id,
            t(label),
            screen::action_tx(&s.input_scope, move |s, _| select_mode(s, mode)),
        );
        item.checked = Some(checked);
        item.muted_label = active_mode != Mode::Off && !checked;
        item.description = reason_key.map(|key| t(key).to_owned());
        item.icon = Some(Rc::new(move || action_menu::item_icon(icon)));
        items.push(Rc::new(item));
    }

    if needs_settings {
        let mut settings_item = Item::new(
            "voice-settings",
            t("voice.live.settings"),
            screen::action_tx(&s.input_scope, |s, _| crate::settings::open_voice(s)),
        );
        settings_item.icon = Some(Rc::new(|| {
            action_menu::item_icon(&rune_theme_codenomad::live_voice::icons::SETTINGS)
        }));
        items.push(Rc::new(settings_item));
    }
    items
}
