//! View rendering for Preferences → Voice (Dictation, Playback & API credentials, Conversation).
mod credentials;
mod dictation;
mod playback;
#[cfg(test)]
mod tests;

use super::Speech;
use crate::settings::preferences::{Owner, Preferences};
use codenomad_client::settings::speech::normalize_speech_settings;
use rune::{El, col};
use rune_theme_codenomad::{Space, layout::Layout};
use std::{cell::RefCell, rc::Rc};

impl Speech {
    pub fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let saved = normalize_speech_settings(prefs.saved(Owner::Server));
        let saving = prefs.speech.saving();
        let server_loaded = prefs.saved(Owner::Server).is_some();
        let server_failed = prefs.speech_server_failed();
        let server_ready = prefs.speech_server_ready();
        let config_unavailable = !active || !prefs.locale_ready() || !prefs.can_retry();
        let fields_disabled = !active || saving || !server_ready;

        let dictation_card =
            self.view_dictation_card(shared, &prefs, config_unavailable, layers, access);
        let playback_card = self.view_playback_card(
            shared,
            &prefs,
            &saved,
            active,
            saving,
            server_loaded,
            server_failed,
            server_ready,
            fields_disabled,
            layers,
            access,
        );
        let conversation_card = self
            .conversation
            .view(self, shared, &prefs, active, layers, access);

        col()
            .full_width()
            .separate(Space::Sm)
            .child(dictation_card)
            .child(playback_card)
            .child(conversation_card)
    }
}
