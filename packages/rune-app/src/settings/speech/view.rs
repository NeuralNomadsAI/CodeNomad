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
