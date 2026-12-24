//! The voice name typed for one provider, saved in that provider's entry.
use codenomad_client::settings::speech::js_trim;
use rune::TextEdit;
use serde_json::{Value, json};

/// Follows the server until edited, and again once the server shows the edit.
#[derive(Default)]
pub(in crate::settings) struct VoiceDraft {
    provider: String,
    baseline: String,
    pub(in crate::settings) edit: TextEdit,
}

impl VoiceDraft {
    pub(super) fn sync(&mut self, provider: &str, saved: &str) {
        let same = self.provider == provider;
        if same && self.edit.text != self.baseline && js_trim(&self.edit.text) != saved {
            return;
        }
        if !same || self.edit.text != saved {
            self.edit = TextEdit::new(saved);
        }
        self.provider = provider.to_owned();
        self.baseline = saved.to_owned();
    }

    pub(super) fn dirty(&self) -> bool {
        !self.provider.is_empty() && js_trim(&self.edit.text) != self.baseline
    }

    /// A blank voice restores the provider's default.
    pub(super) fn patch(&self, field: &str) -> Option<Value> {
        let voice = js_trim(&self.edit.text);
        let value = (!voice.is_empty()).then_some(voice);
        self.dirty()
            .then(|| json!({ "soundProviders": { &self.provider: { field: value } } }))
    }
}
