use super::Ui;
use crate::agent_forms::{self, Drafts};
use rune::edit::TextEdit;
const MAX_SAVED_DRAFT_SESSIONS: usize = 64;
const MAX_SAVED_OWNER_HINTS: usize = MAX_SAVED_DRAFT_SESSIONS * 8;

#[derive(Default)]
pub(crate) struct SavedDrafts {
    entries: std::collections::HashMap<(String, String, String), SavedSessionDrafts>,
    order: std::collections::VecDeque<(String, String, String)>,
    owner_hints: std::collections::HashMap<(String, String, String), String>,
    owner_hint_order: std::collections::VecDeque<(String, String, String)>,
}

struct SavedSessionDrafts {
    drafts: Drafts,
    reasons: std::collections::HashMap<String, TextEdit>,
}

impl SavedDrafts {
    fn record_owner_hint(&mut self, base: &str, workspace: &str, request_id: &str, owner: &str) {
        let key = (base.to_owned(), workspace.to_owned(), request_id.to_owned());
        self.owner_hints.insert(key.clone(), owner.to_owned());
        self.owner_hint_order.retain(|existing| existing != &key);
        self.owner_hint_order.push_back(key);
        while self.owner_hint_order.len() > MAX_SAVED_OWNER_HINTS {
            if let Some(oldest) = self.owner_hint_order.pop_front() {
                self.owner_hints.remove(&oldest);
            }
        }
    }

    pub(crate) fn save(&mut self, base: &str, workspace: &str, session: &str, ui: &Ui) {
        let active_key = (base.to_owned(), workspace.to_owned(), session.to_owned());
        if !ui.has_unsaved_form_drafts() {
            self.remove_key(&active_key);
            return;
        }
        let mut by_owner: std::collections::HashMap<
            String,
            (Drafts, std::collections::HashMap<String, TextEdit>),
        > = std::collections::HashMap::new();
        if ui.drafts.values().any(agent_forms::Draft::is_dirty) {
            for ((form_id, field_key), draft) in &ui.drafts {
                if !draft.is_dirty() {
                    continue;
                }
                let owner = ui
                    .forms
                    .iter()
                    .find(|f| f.id == *form_id)
                    .map(|f| match &f.owner {
                        crate::agent_api::FormOwner::Global(_) => "global".to_owned(),
                        crate::agent_api::FormOwner::OtherSession(sid) => sid.clone(),
                        crate::agent_api::FormOwner::Session => session.to_owned(),
                    })
                    .or_else(|| {
                        self.owner_hints
                            .get(&(base.to_owned(), workspace.to_owned(), form_id.clone()))
                            .cloned()
                    })
                    .unwrap_or_else(|| session.to_owned());
                self.record_owner_hint(base, workspace, form_id, &owner);
                let mut copy = draft.clone();
                copy.edit.focused = false;
                copy.custom.focused = false;
                by_owner
                    .entry(owner)
                    .or_default()
                    .0
                    .insert((form_id.clone(), field_key.clone()), copy);
            }
        }
        for (perm_id, edit) in &ui.reasons {
            if edit.text.is_empty() {
                continue;
            }
            let owner = ui
                .permissions
                .iter()
                .find(|p| p.id == *perm_id)
                .map(|p| p.target_session(session))
                .filter(|sid| !sid.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    self.owner_hints
                        .get(&(base.to_owned(), workspace.to_owned(), perm_id.clone()))
                        .cloned()
                })
                .unwrap_or_else(|| session.to_owned());
            self.record_owner_hint(base, workspace, perm_id, &owner);
            let mut copy = edit.clone();
            copy.focused = false;
            by_owner
                .entry(owner)
                .or_default()
                .1
                .insert(perm_id.clone(), copy);
        }
        if !by_owner.contains_key(session) {
            self.remove_key(&active_key);
        }
        for (owner, (drafts, mut reasons)) in by_owner {
            let key = (base.to_owned(), workspace.to_owned(), owner);
            if drafts.is_empty() && reasons.is_empty() {
                self.remove_key(&key);
                continue;
            }
            if let Some(existing) = self.entries.get_mut(&key) {
                for (k, v) in drafts {
                    existing.drafts.insert(k, v);
                }
                for (k, v) in reasons {
                    existing.reasons.insert(k, v);
                }
                existing.reasons.shrink_to_fit();
            } else {
                reasons.shrink_to_fit();
                self.entries
                    .insert(key.clone(), SavedSessionDrafts { drafts, reasons });
            }
            self.order.retain(|existing| existing != &key);
            self.order.push_back(key);
        }
        while self.order.len() > MAX_SAVED_DRAFT_SESSIONS {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
                self.owner_hints.retain(|(b, ws, _), owner| {
                    !(b == &evicted.0 && ws == &evicted.1 && owner == &evicted.2)
                });
                self.owner_hint_order
                    .retain(|k| self.owner_hints.contains_key(k));
            }
        }
    }

    pub(crate) fn take(
        &mut self,
        base: &str,
        workspace: &str,
        _session: &str,
    ) -> Option<(Drafts, std::collections::HashMap<String, TextEdit>)> {
        let matching_keys: Vec<_> = self
            .entries
            .keys()
            .filter(|(b, ws, _)| b == base && ws == workspace)
            .cloned()
            .collect();
        if matching_keys.is_empty() {
            return None;
        }
        let mut drafts = Drafts::new();
        let mut reasons = std::collections::HashMap::new();
        for key in matching_keys {
            self.order.retain(|existing| existing != &key);
            if let Some(saved) = self.entries.remove(&key) {
                drafts.extend(saved.drafts);
                reasons.extend(saved.reasons);
            }
        }
        (!drafts.is_empty() || !reasons.is_empty()).then_some((drafts, reasons))
    }

    pub(crate) fn remove_session(&mut self, workspace: &str, session: &str) {
        self.entries
            .retain(|(_, ws, ses), _| !(ws == workspace && ses == session));
        self.order
            .retain(|(_, ws, ses)| !(ws == workspace && ses == session));
        self.owner_hints
            .retain(|(_, ws, _), owner| !(ws == workspace && owner == session));
        self.owner_hint_order
            .retain(|k| self.owner_hints.contains_key(k));
    }

    pub(crate) fn remove_workspace(&mut self, workspace: &str) {
        self.entries.retain(|(_, ws, _), _| ws != workspace);
        self.order.retain(|(_, ws, _)| ws != workspace);
        self.owner_hints.retain(|(_, ws, _), _| ws != workspace);
        self.owner_hint_order
            .retain(|k| self.owner_hints.contains_key(k));
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.owner_hints.clear();
        self.owner_hint_order.clear();
    }

    fn remove_key(&mut self, key: &(String, String, String)) {
        self.entries.remove(key);
        self.order.retain(|existing| existing != key);
    }
}
