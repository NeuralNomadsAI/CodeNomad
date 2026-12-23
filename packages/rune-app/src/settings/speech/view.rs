//! View rendering for Preferences → Voice (Dictation, Playback, Conversation, Advanced).
mod advanced;
mod dictation;
mod playback;
#[cfg(test)]
mod tests;

use super::Speech;
use crate::{settings::preferences::Preferences, strings::t};
use codenomad_client::settings::speech::{SoundKey, SoundProvider, SpeechCapabilities};
use rune::{El, col};
use rune_theme_codenomad::{Space, layout::Layout, settings as chrome};
use std::{cell::RefCell, rc::Rc};

/// `(id, selector label)` of the providers able to serve a direction. Equal names show their id.
fn provider_choices(
    caps: &SpeechCapabilities,
    able: fn(&SoundProvider) -> bool,
) -> Vec<(String, String)> {
    let listed: Vec<&SoundProvider> = caps.sound_providers.iter().filter(|p| able(p)).collect();
    listed
        .iter()
        .map(|provider| {
            let repeated = listed.iter().filter(|p| p.name == provider.name).count() > 1;
            let label = if repeated {
                format!("{} ({})", provider.name, provider.id)
            } else {
                provider.name.clone()
            };
            (provider.id.clone(), label)
        })
        .collect()
}

impl Speech {
    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
        open_providers: fn(&mut S, &mut rune::Tx),
    ) -> El {
        let prefs = shared.borrow();
        let config_unavailable = !active || !prefs.locale_ready() || !prefs.can_retry();
        let unregistered = self.loaded_capabilities().is_some_and(|caps| {
            !caps.sound_providers.is_empty()
                && caps
                    .sound_providers
                    .iter()
                    .all(|provider| provider.key == SoundKey::Missing)
        });
        let link = unregistered.then(|| {
            chrome::trailing_action_row().child(
                chrome::text_link_button(
                    t("settings.sound.addProvider"),
                    false,
                    move |s: &mut S, tx| {
                        access(s).sound.open = true;
                        open_providers(s, tx);
                    },
                )
                .key("speech-open-providers"),
            )
        });
        let dictation_card =
            self.view_dictation_card(shared, &prefs, active, config_unavailable, layers, access);
        let playback_card = self.view_playback_card(shared, &prefs, active, layers, access);
        let conversation_card = self
            .conversation
            .view(self, shared, &prefs, active, layers, access);
        let advanced_card = self.view_advanced_card(shared, &prefs, active, layers, access);

        col()
            .full_width()
            .separate(Space::Sm)
            .children(link)
            .child(dictation_card)
            .child(playback_card)
            .child(conversation_card)
            .child(advanced_card)
    }
}
