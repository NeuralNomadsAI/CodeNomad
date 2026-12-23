//! Preferences › Providers › Sound: the server's registered sound providers.
#[cfg(test)]
mod tests;
mod view;

use codenomad_client::{
    runtime::{SystemTime, UNIX_EPOCH},
    settings::speech::{
        DEFAULT_STT_MODEL, DEFAULT_TTS_MODEL, GEMINI_PROVIDER, OPENAI_PROVIDER,
        SUGGESTED_GEMINI_LIVE_MODEL, SUGGESTED_OPENAI_LIVE_MODEL, SoundKey, SoundProvider, js_trim,
        same_base_url, valid_base_url,
    },
};
use rune::TextEdit;
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum Field {
    Name,
    BaseUrl,
    Key,
    SttModel,
    TtsModel,
    LiveModel,
}

impl Field {
    const ALL: [Self; 6] = [
        Self::Name,
        Self::BaseUrl,
        Self::Key,
        Self::SttModel,
        Self::TtsModel,
        Self::LiveModel,
    ];

    fn json(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::BaseUrl => "baseUrl",
            Self::Key => "apiKey",
            Self::SttModel => "sttModel",
            Self::TtsModel => "ttsModel",
            Self::LiveModel => "liveModel",
        }
    }
}

/// OpenAI and Gemini are known services: without a name or URL, and connected by their key.
fn fixed(id: &str) -> bool {
    id == OPENAI_PROVIDER || id == GEMINI_PROVIDER
}

/// Whether the group lists this provider; the others are offered by its picker.
fn connected(provider: &SoundProvider) -> bool {
    provider.key != SoundKey::Missing || !fixed(&provider.id)
}

/// The connect or edit form, a snapshot of its provider taken when opened.
pub(in crate::settings) struct Form {
    pub(in crate::settings) id: String,
    /// Opened by Connect rather than by a card's pencil.
    pub(super) connecting: bool,
    has_key: bool,
    pub(in crate::settings) fields: [TextEdit; 6],
    opened: [String; 6],
}

impl Form {
    fn new(id: String, connecting: bool, has_key: bool, opened: [String; 6]) -> Self {
        Self {
            id,
            connecting,
            has_key,
            fields: std::array::from_fn(|index| TextEdit::new(&opened[index])),
            opened,
        }
    }

    fn add() -> Self {
        // Never a removed provider's id: a selection may still name it.
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis());
        Self::new(
            format!("custom-{millis:x}"),
            true,
            false,
            Default::default(),
        )
    }

    fn connect(provider: &SoundProvider) -> Self {
        Self {
            connecting: true,
            ..Self::edit(provider)
        }
    }

    fn edit(provider: &SoundProvider) -> Self {
        let opened =
            Field::ALL.map(|field| {
                match field {
                    Field::Name => Some(&provider.name),
                    Field::BaseUrl => provider.base_url.as_ref(),
                    Field::Key => None,
                    // OpenAI's default is shown as the placeholder of a blank field.
                    Field::SttModel => provider.stt_model.as_ref().filter(|model| {
                        provider.id != OPENAI_PROVIDER || *model != DEFAULT_STT_MODEL
                    }),
                    Field::TtsModel => provider.tts_model.as_ref().filter(|model| {
                        provider.id != OPENAI_PROVIDER || *model != DEFAULT_TTS_MODEL
                    }),
                    Field::LiveModel => provider.live_model.as_ref(),
                }
                .cloned()
                .unwrap_or_default()
            });
        let has_key = provider.key == SoundKey::Saved;
        let mut form = Self::new(provider.id.clone(), false, has_key, opened);
        // A provider being set up gets a conversation model, saved with its key.
        if !form.compatible() && provider.key == SoundKey::Missing && provider.live_model.is_none()
        {
            let model = if form.id == GEMINI_PROVIDER {
                SUGGESTED_GEMINI_LIVE_MODEL
            } else {
                SUGGESTED_OPENAI_LIVE_MODEL
            };
            form.fields[Field::LiveModel as usize] = TextEdit::new(model);
        }
        form
    }

    fn compatible(&self) -> bool {
        !fixed(&self.id)
    }

    /// The fields on screen: connecting OpenAI or Gemini asks for the key alone.
    fn asks(&self, field: Field) -> bool {
        self.shows(field) && (field == Field::Key || !self.connecting || self.compatible())
    }

    /// The fields of what this provider can do.
    fn shows(&self, field: Field) -> bool {
        match field {
            Field::Name | Field::BaseUrl => self.compatible(),
            Field::Key => true,
            Field::SttModel | Field::TtsModel => self.id != GEMINI_PROVIDER,
            Field::LiveModel => !self.compatible(),
        }
    }

    /// What a blank model field stands for.
    fn default_model(&self, field: Field) -> Option<&'static str> {
        match field {
            Field::SttModel => Some(DEFAULT_STT_MODEL),
            Field::TtsModel => Some(DEFAULT_TTS_MODEL),
            _ => None,
        }
        .filter(|_| self.id == OPENAI_PROVIDER)
    }

    fn value(&self, field: Field) -> &str {
        js_trim(&self.fields[field as usize].text)
    }

    /// The server takes only an `http` or `https` URL.
    fn refused_url(&self) -> bool {
        self.compatible() && !valid_base_url(self.value(Field::BaseUrl))
    }

    /// The saved key stays with the URL it was saved for.
    fn keeps_key(&self) -> bool {
        self.has_key
            && same_base_url(
                self.value(Field::BaseUrl),
                &self.opened[Field::BaseUrl as usize],
            )
    }

    pub(in crate::settings) fn patch(&self) -> Option<Value> {
        let incomplete = if self.compatible() {
            self.value(Field::Name).is_empty() || self.value(Field::BaseUrl).is_empty()
        } else {
            self.connecting && self.value(Field::Key).is_empty()
        };
        if incomplete {
            return None;
        }
        let mut entry = Map::new();
        for field in Field::ALL.into_iter().filter(|field| self.shows(*field)) {
            let value = self.value(field);
            let changed = match field {
                Field::Key => !value.is_empty(),
                _ => value != self.opened[field as usize],
            };
            if changed {
                // A blanked model is removed.
                entry.insert(
                    field.json().into(),
                    json!((!value.is_empty()).then_some(value)),
                );
            }
        }
        // A typed key is saved with the URL shown beside it.
        if self.compatible() && entry.contains_key("apiKey") {
            entry.insert("baseUrl".into(), json!(self.value(Field::BaseUrl)));
        }
        (!entry.is_empty()).then(|| json!({ "soundProviders": { &self.id: entry } }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Removal {
    Key,
    Provider,
}

impl Removal {
    fn patch(self, id: &str) -> Value {
        let entry = match self {
            Self::Key => json!({ "apiKey": null }),
            Self::Provider => Value::Null,
        };
        json!({ "soundProviders": { id: entry } })
    }
}

#[derive(Default)]
pub(in crate::settings) struct Sound {
    /// The Providers section is on screen; each host sets it before polling.
    pub(in crate::settings) shown: bool,
    pub(in crate::settings) open: bool,
    /// The picker's choice by id, blank for a compatible service; the first offered otherwise.
    selected: Option<String>,
    pub(in crate::settings) form: Option<Form>,
    /// A removal awaiting its second press.
    pub(super) confirm: Option<(String, Removal)>,
    /// The dialog closes once its save is confirmed.
    pub(super) submitted: bool,
}

impl Sound {
    /// A connected service leaves the picker, which must not return to it once removed.
    pub(super) fn sync(&mut self, providers: &[SoundProvider]) {
        self.selected
            .take_if(|id| providers.iter().any(|p| p.id == *id && connected(p)));
    }

    /// Leaving the group, or signing out, drops what was typed and disarms a removal.
    pub(super) fn leave(&mut self) {
        self.submitted = false;
        self.form = None;
        self.confirm = None;
    }

    /// Escape and the dialog's close button.
    pub(in crate::settings) fn dismiss_modal(&mut self) -> bool {
        let open = self.form.is_some() || self.confirm.is_some();
        self.leave();
        open
    }
}
