//! The model list behind the composer's and the Missions' model fields: search, favorites,
//! recents, provider sections, stars and keyboard navigation. Callers supply the rows and a
//! [`Host`] that owns the open list's search text and highlight.
mod catalog;
mod groups;
pub(crate) mod mission;
pub(crate) mod mission_selectors;
mod view;

pub(crate) use catalog::{Candidate, Entry, entries, ref_pair};
pub(crate) use view::{Listing, overlay, picker_step};

use rune::{El, Tx, edit::TextEdit};
use std::collections::{HashMap, HashSet};

/// The shared model preferences: a star set from any model list shows in all of them.
pub(crate) trait ModelPreferences {
    fn favorites(&self) -> Vec<(String, String)>;
    fn toggle_favorite(&self, provider_id: &str, model_id: &str);
    fn favorites_only(&self) -> bool;
    fn set_favorites_only(&self, enabled: bool);
    fn recents(&self) -> Vec<(String, String)>;
    fn hidden(&self) -> HashMap<String, HashSet<String>>;
}

/// The highlighted row's position and `(provider, model)` identity.
pub(crate) type Highlight<'a> = (&'a mut Option<usize>, &'a mut Option<(String, String)>);

/// Search text and highlight of one open list.
#[derive(Default)]
pub(crate) struct PickerState {
    pub search: TextEdit,
    active: Option<usize>,
    active_id: Option<(String, String)>,
}

impl PickerState {
    pub(crate) fn active(&self) -> (Option<usize>, Option<&(String, String)>) {
        (self.active, self.active_id.as_ref())
    }

    pub(crate) fn highlight(&mut self) -> Highlight<'_> {
        (&mut self.active, &mut self.active_id)
    }
}

/// The field that opened the list. Every callback asks [`Host::live`] first.
pub(crate) trait Host: 'static {
    type State: 'static;
    fn live(&self, state: &mut Self::State) -> bool;
    /// The search text, or a discarded one once the list is gone.
    fn search<'a>(&self, state: &'a mut Self::State) -> &'a mut TextEdit;
    fn highlight<'a>(&self, state: &'a mut Self::State) -> Option<Highlight<'a>>;
    fn choose(&self, state: &mut Self::State, entry: &Entry, focus_visible: bool, tx: &mut Tx);
    fn close(&self, state: &mut Self::State, focus_trigger: bool, focus_visible: bool, tx: &mut Tx);
    fn preferences(&self) -> &dyn ModelPreferences;
    /// Whether the list ends with "Manage Providers".
    fn manages_providers(&self) -> bool;
    fn open_providers(&self, state: &mut Self::State, tx: &mut Tx);
    fn decorate_list(&self, list: El) -> El {
        list
    }
}
