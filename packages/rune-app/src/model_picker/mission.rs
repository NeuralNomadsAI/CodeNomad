//! A Mission role's fields: the model field with the shared list over the catalogue, and the
//! agent and variant selects.
use super::{
    Candidate, Entry, Highlight, Host, Listing, ModelPreferences, PickerState, entries, overlay,
};
use crate::strings::t;
use codenomad_client::settings::missions::{MissionModelRef, ProfileModel};
use rune::{El, Tx, edit::TextEdit};
use rune_theme_codenomad::{composer::model_picker::ModelPickerFrame, settings as chrome};
use std::{collections::BTreeMap, rc::Rc};

/// The form owning a model field.
pub(crate) trait Field: Clone + 'static {
    type State: 'static;
    /// The search text, or a discarded one once the form is gone.
    fn search<'a>(&self, state: &'a mut Self::State) -> &'a mut TextEdit;
    /// The highlight while this field's list is the open one.
    fn highlight<'a>(&self, state: &'a mut Self::State) -> Option<Highlight<'a>>;
    /// Opening and closing both start from an empty search.
    fn set_open(&self, state: &mut Self::State, open: bool);
    fn choose(&self, state: &mut Self::State, model: Option<MissionModelRef>);
    fn open_providers(&self) -> Option<fn(&mut Self::State, &mut Tx)>;
}

pub(crate) struct FieldView<'a> {
    /// The closed field is `{key}-trigger`.
    pub key: &'a str,
    pub label: &'a str,
    /// Fills its row instead of taking the settings picker width.
    pub fill: bool,
    pub frame: &'static ModelPickerFrame,
    pub disabled: bool,
    /// Set while this field's list is open.
    pub open: Option<&'a PickerState>,
    pub preferences: Rc<dyn ModelPreferences>,
}

pub(crate) struct Choices<'a> {
    pub models: &'a [ProfileModel],
    pub known_names: Option<&'a BTreeMap<(String, String), String>>,
    pub current: Option<&'a MissionModelRef>,
    /// True when the field explicitly stores `null` (`FieldChoice::Default`) rather than inheriting.
    pub explicit_empty: bool,
    /// Optional first row representing "no explicit model" (e.g. `Inherit`).
    pub top_choice: Option<&'a str>,
    /// Closed trigger label when `current` and `top_choice` are both `None`.
    pub empty_label: &'a str,
}

impl Choices<'_> {
    fn catalogued(&self) -> Option<&ProfileModel> {
        let current = self.current?;
        self.models
            .iter()
            .find(|m| m.provider_id == current.provider_id && m.id == current.id)
    }

    fn unavailable_name(&self, saved: &MissionModelRef) -> String {
        let display = self
            .known_names
            .and_then(|names| names.get(&(saved.provider_id.clone(), saved.id.clone())))
            .cloned()
            .unwrap_or_else(|| format!("{}/{}", saved.provider_id, saved.id));
        format!("{display} · {}", t("missions.control.profiles.unavailable"))
    }

    fn closed_label(&self) -> String {
        let Some(saved) = self.current else {
            return if self.explicit_empty {
                self.empty_label.to_owned()
            } else {
                self.top_choice.unwrap_or(self.empty_label).to_owned()
            };
        };
        let Some(model) = self.catalogued() else {
            return self.unavailable_name(saved);
        };
        let label = format!("{} · {}", model.provider_name, model.name);
        let homonyms = self
            .models
            .iter()
            .filter(|m| m.provider_name == model.provider_name && m.name == model.name)
            .count();
        if homonyms > 1 {
            format!("{label} ({}/{})", model.provider_id, model.id)
        } else {
            label
        }
    }

    fn entries(&self) -> Vec<Entry> {
        let reference =
            |provider: &str, id: &str| serde_json::json!({ "providerID": provider, "id": id });
        let mut candidates: Vec<Candidate> = self
            .models
            .iter()
            .map(|m| Candidate {
                provider_id: m.provider_id.clone(),
                model_id: m.id.clone(),
                provider_label: m.provider_name.clone(),
                name: m.name.clone(),
                reference: reference(&m.provider_id, &m.id),
                unavailable: false,
            })
            .collect();
        if let Some(saved) = self.current
            && self.catalogued().is_none()
        {
            candidates.push(Candidate {
                provider_id: saved.provider_id.clone(),
                model_id: saved.id.clone(),
                provider_label: self
                    .models
                    .iter()
                    .find(|m| m.provider_id == saved.provider_id)
                    .map_or_else(|| saved.provider_id.clone(), |m| m.provider_name.clone()),
                name: self.unavailable_name(saved),
                reference: reference(&saved.provider_id, &saved.id),
                unavailable: true,
            });
        }
        let mut all = Vec::with_capacity(candidates.len() + usize::from(self.top_choice.is_some()));
        if let Some(top) = self.top_choice {
            all.push(Entry::default_choice(top));
        }
        all.extend(entries(candidates));
        all
    }
}

struct FieldHost<F> {
    field: F,
    trigger: String,
    current: Option<MissionModelRef>,
    explicit_empty: bool,
    preferences: Rc<dyn ModelPreferences>,
}

impl<F: Field> Host for FieldHost<F> {
    type State = F::State;

    fn live(&self, s: &mut F::State) -> bool {
        self.field.highlight(s).is_some()
    }

    fn search<'a>(&self, s: &'a mut F::State) -> &'a mut TextEdit {
        self.field.search(s)
    }

    fn highlight<'a>(&self, s: &'a mut F::State) -> Option<Highlight<'a>> {
        self.field.highlight(s)
    }

    fn choose(&self, s: &mut F::State, entry: &Entry, focus_visible: bool, tx: &mut Tx) {
        if entry.unavailable {
            return;
        }
        let same = match &self.current {
            Some(current) => {
                current.provider_id == entry.provider_id && current.id == entry.model_id
            }
            None => entry.default && !self.explicit_empty,
        };
        if !same {
            // Switching models drops the variant.
            let model = (!entry.default).then(|| MissionModelRef {
                provider_id: entry.provider_id.clone(),
                id: entry.model_id.clone(),
                variant: None,
            });
            self.field.choose(s, model);
        }
        self.close(s, true, focus_visible, tx);
    }

    fn close(&self, s: &mut F::State, focus_trigger: bool, focus_visible: bool, tx: &mut Tx) {
        self.field.set_open(s, false);
        if focus_trigger {
            tx.focus(self.trigger.as_str(), focus_visible);
        }
    }

    fn preferences(&self) -> &dyn ModelPreferences {
        &*self.preferences
    }

    fn manages_providers(&self) -> bool {
        self.field.open_providers().is_some()
    }

    fn open_providers(&self, s: &mut F::State, tx: &mut Tx) {
        if let Some(open) = self.field.open_providers() {
            open(s, tx);
        }
    }
}

/// The closed field, plus its list in `layers` while open.
pub(crate) fn view<F: Field>(
    field: F,
    view: FieldView<'_>,
    choices: Choices<'_>,
    layers: &mut Vec<El>,
) -> El {
    let value = choices.closed_label();
    let frame = view.frame;
    let trigger = format!("{}-trigger", view.key);
    let open = view.open.filter(|_| !view.disabled);
    let picker = if view.fill {
        chrome::full_picker(view.key, view.label, &[value.as_str()])
    } else {
        chrome::picker(view.key, view.label, &[value.as_str()])
    };
    let is_open = open.is_some();
    let toggle = field.clone();
    let control = picker
        .current(Some(&value))
        .popover_key(frame.menu)
        .disabled(view.disabled)
        .open(is_open)
        .on_toggle_tx(move |s: &mut F::State, tx| {
            toggle.set_open(s, !is_open);
            if !is_open {
                tx.focus(frame.search, tx.focus_visible());
            }
        })
        .build_trigger();
    if let Some(state) = open {
        let current = if choices.explicit_empty {
            Some(serde_json::Value::Null)
        } else {
            choices.current.map(|m| {
                serde_json::json!({ "providerID": m.provider_id.as_str(), "id": m.id.as_str() })
            })
        };
        overlay(
            FieldHost {
                field,
                trigger: trigger.clone(),
                current: choices.current.cloned(),
                explicit_empty: choices.explicit_empty,
                preferences: view.preferences,
            },
            Listing {
                entries: Rc::new(choices.entries()),
                search: &state.search,
                current: current.as_ref(),
                active: state.active(),
                keep_current: true,
                disabled: false,
                frame,
                anchor: &trigger,
                label: view.label,
                viewport_width: None,
            },
            layers,
        );
    }
    control
}

/// A role's agent or variant select: the default choice over the offered values.
pub(crate) struct Select<'a> {
    pub key: &'a str,
    pub role: &'a str,
    /// The field's name; it also tells apart a value spelled like the default.
    pub kind: &'a str,
    /// Fills its row instead of taking the settings picker width.
    pub fill: bool,
    pub disabled: bool,
    pub open: bool,
    /// The saved value, listed as unavailable when `available` lacks it.
    pub current: Option<&'a str>,
    pub default_label: &'a str,
}

/// Appends `candidate`, telling it apart with `disambiguator` when already listed.
pub(crate) fn push_unique_label(labels: &mut Vec<String>, candidate: String, disambiguator: &str) {
    if !labels.contains(&candidate) {
        labels.push(candidate);
        return;
    }
    let mut unique = format!("{candidate} ({disambiguator})");
    let mut suffix = 2usize;
    while labels.contains(&unique) {
        unique = format!("{candidate} ({disambiguator} #{suffix})");
        suffix += 1;
    }
    labels.push(unique);
}

/// The labels and values of a [`Select`], and the saved value's position.
fn options<'a>(
    view: &Select<'_>,
    available: impl IntoIterator<Item = &'a str>,
) -> (Vec<String>, Vec<Option<String>>, usize) {
    let available: Vec<&str> = available.into_iter().collect();
    let mut labels = vec![view.default_label.to_owned()];
    let mut values: Vec<Option<String>> = vec![None];
    if let Some(saved) = view.current
        && !available.iter().any(|&item| item == saved)
    {
        let unavailable = t("missions.control.profiles.unavailable");
        push_unique_label(&mut labels, format!("{saved} · {unavailable}"), saved);
        values.push(Some(saved.to_owned()));
    }
    for item in available {
        let candidate = if item == view.default_label || labels.iter().any(|label| label == item) {
            format!("{item} · {}", view.kind)
        } else {
            item.to_owned()
        };
        push_unique_label(&mut labels, candidate, item);
        values.push(Some(item.to_owned()));
    }
    let current_index = view
        .current
        .and_then(|saved| values.iter().position(|v| v.as_deref() == Some(saved)))
        .unwrap_or(0);
    (labels, values, current_index)
}

/// `choose` receives every pick, the current value included, after the list closes.
pub(crate) fn select<'a, S: 'static>(
    view: Select<'_>,
    available: impl IntoIterator<Item = &'a str>,
    set_open: impl Fn(&mut S, bool) + Clone + 'static,
    choose: impl Fn(&mut S, Option<String>) + 'static,
    layers: &mut Vec<El>,
) -> El {
    let (labels, values, current_index) = options(&view, available);
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let label = format!("{} · {}", view.role, view.kind);
    let picker = if view.fill {
        chrome::full_picker(view.key, &label, &refs)
    } else {
        chrome::picker(view.key, &label, &refs)
    };
    let is_open = view.open && !view.disabled;
    let toggle = set_open.clone();
    let close = set_open.clone();
    let control = picker
        .current(Some(refs[current_index]))
        .disabled(view.disabled)
        .open(is_open)
        .on_toggle(move |s: &mut S| toggle(s, !is_open))
        .on_close(move |s: &mut S| close(s, false));
    let control = control.on_choose(move |s: &mut S, value, _| {
        set_open(s, false);
        if let Some(pos) = labels.iter().position(|label| label == value) {
            choose(s, values[pos].clone());
        }
    });
    chrome::build_picker(control, layers)
}
