//! View rendering for Preferences → Voice (Dictation, Playback, Conversation).
mod dictation;
mod options;
mod playback;
#[cfg(test)]
mod tests;

use super::{Speech, voice::VoiceDraft};
use crate::{settings::preferences::Preferences, strings::t};
use codenomad_client::settings::speech::{SoundProvider, SpeechCapabilities};
use rune::{El, TextEdit, col};
use rune_theme_codenomad::{
    Space, form_controls,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

/// `(id, label, unavailable)` of the providers able to serve a direction, and of the chosen one
/// even while it cannot: a selection is shown, never moved. Its id is empty when nothing is chosen.
/// A name repeated, or taken by a device engine, shows its id.
fn provider_choices(
    caps: &SpeechCapabilities,
    able: fn(&SoundProvider) -> bool,
    chosen: Option<&str>,
    reserved: &[&str],
) -> Vec<(String, String, bool)> {
    let listed: Vec<&SoundProvider> = caps
        .sound_providers
        .iter()
        .filter(|p| able(p) || chosen == Some(p.id.as_str()))
        .collect();
    let mut choices: Vec<_> = listed
        .iter()
        .map(|provider| {
            let name = provider.name.as_str();
            let repeated = listed.iter().filter(|p| p.name == name).count() > 1;
            let mut label = if repeated || reserved.contains(&name) {
                format!("{name} ({})", provider.id)
            } else {
                name.to_owned()
            };
            let unavailable = !able(provider);
            if unavailable {
                label = format!("{label} ({})", t("settings.voice.notConfigured"));
            }
            (provider.id.clone(), label, unavailable)
        })
        .collect();
    if chosen.is_none() && !caps.sound_providers.is_empty() {
        let label = t("settings.voice.notConfigured").to_owned();
        choices.push((String::new(), label, true));
    }
    choices
}

/// The `+` of each card's first row: Providers → Voice, on its picker.
fn add_provider<S: 'static>(
    key: &str,
    access: fn(&mut S) -> &mut Speech,
    open_providers: fn(&mut S, &mut rune::Tx),
) -> El {
    let label = t("settings.sound.addProvider");
    chrome::tool_icon_button("plus", label, false, move |s: &mut S, tx| {
        access(s).sound.open = true;
        open_providers(s, tx);
        tx.focus_when_shown("sound-connect-select-trigger", tx.focus_visible());
    })
    .key(key)
}

/// A provider's voice, in the Fonts field: empty is the provider's default, and Save shows once
/// it is edited.
#[allow(clippy::too_many_arguments)]
pub(in crate::settings::speech) fn voice_field<S: 'static>(
    draft: &VoiceDraft,
    key: &str,
    save_key: &str,
    label: &str,
    disabled: bool,
    saving: bool,
    edit: impl Fn(&mut S) -> &mut TextEdit + 'static,
    save: impl Fn(&mut S) + Clone + 'static,
) -> El {
    let submit = save.clone();
    let field = form_controls::build_text_input(
        layout::hinted_literal_field(
            &draft.edit,
            t("settings.appearance.fonts.defaultPlaceholder"),
        )
        .label(label)
        .disabled(disabled)
        .on_edit(edit)
        .on_submit(move |s: &mut S, _| submit(s)),
    )
    .key(key);
    let button = draft.dirty().then(|| {
        let action = t(if saving {
            "settings.speech.save.saving"
        } else {
            "settings.speech.save.action"
        });
        chrome::trailing_action_row().child(
            chrome::primary_action(action, disabled, save)
                .busy(saving)
                .key(save_key),
        )
    });
    chrome::row_with_notes(chrome::field_row(label, None, field), button)
}

impl Speech {
    /// `shared` is the page's server when reachable, `device` this computer: what this device
    /// plays and shows stays its own.
    #[allow(clippy::too_many_arguments)]
    pub fn view<S: 'static>(
        &self,
        shared: Option<&Rc<RefCell<Preferences>>>,
        server_status: Option<El>,
        device: &Rc<RefCell<Preferences>>,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
        open_providers: fn(&mut S, &mut rune::Tx),
    ) -> El {
        let prefs = shared.map(|shared| shared.borrow());
        let unreachable = if server_status.is_some() {
            server_status
        } else if let (Some(shared), Some(prefs)) = (shared, prefs.as_deref()) {
            // One retry for the whole page while the server cannot be read, this computer included.
            let own_failed = !Rc::ptr_eq(shared, device) && device.borrow().speech_server_failed();
            let failed = self.cap_failed() || prefs.speech_server_failed() || own_failed;
            failed.then(|| {
                let retry_shared = shared.clone();
                let retry_device = own_failed.then(|| device.clone());
                rune_theme_codenomad::feedback::retry_row(
                    t("settings.speech.status.error"),
                    chrome::secondary_action(
                        t("settings.voice.retry"),
                        !active || prefs.speech.saving() || !prefs.can_retry(),
                        move |s: &mut S| {
                            if let Some(device) = &retry_device {
                                device.borrow_mut().refresh_speech_server();
                            }
                            let sp = access(s);
                            sp.conversation.retry();
                            sp.request_retry(&mut retry_shared.borrow_mut());
                        },
                    )
                    .key("speech-retry"),
                )
            })
        } else {
            None
        };
        let add = |key| {
            shared
                .is_some()
                .then(|| add_provider(key, access, open_providers))
        };
        let dictation_card = self.view_dictation_card(
            shared,
            device,
            prefs.as_deref(),
            active,
            add("speech-add-dictation"),
            layers,
            access,
        );
        let playback_card = self.view_playback_card(
            shared,
            device,
            prefs.as_deref(),
            active,
            add("speech-add-playback"),
            layers,
            access,
        );
        let conversation_card = match (shared, prefs.as_deref()) {
            (Some(shared), Some(prefs)) => Some(self.conversation.view(
                self,
                shared,
                prefs,
                active,
                add_provider("speech-add-conversation", access, open_providers),
                layers,
                access,
            )),
            _ => None,
        };

        col()
            .full_width()
            .separate(Space::Sm)
            .children(unreachable)
            .child(dictation_card)
            .child(playback_card)
            .children(conversation_card)
    }
}
