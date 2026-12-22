use super::Ui;
use crate::agent_api::FormOwner;
use crate::agent_forms::{self, Drafts};
use rune::edit::TextEdit;
use std::collections::{HashMap, VecDeque};

const MAX_SAVED_DRAFT_SESSIONS: usize = 64;
const MAX_SAVED_OWNER_HINTS: usize = MAX_SAVED_DRAFT_SESSIONS * 8;

#[derive(Default)]
pub(crate) struct SavedDrafts {
    entries: HashMap<(String, String, String), SavedSessionDrafts>,
    order: VecDeque<(String, String, String)>,
    owner_hints: HashMap<(String, String, String), String>,
    owner_hint_order: VecDeque<(String, String, String)>,
}

#[derive(Default)]
struct SavedSessionDrafts {
    drafts: Drafts,
    reasons: HashMap<String, TextEdit>,
    directories: HashMap<String, String>,
}

#[derive(Default)]
pub(crate) struct RestoredDrafts {
    pub(super) fields: Drafts,
    pub(super) directories: HashMap<String, String>,
    pub(super) reason_owners: HashMap<String, String>,
}

impl std::ops::Deref for RestoredDrafts {
    type Target = Drafts;

    fn deref(&self) -> &Drafts {
        &self.fields
    }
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
        let mut by_owner: HashMap<String, (Drafts, HashMap<String, TextEdit>)> = HashMap::new();
        if ui.drafts.values().any(agent_forms::Draft::is_dirty) {
            for ((form_id, field_key), draft) in &ui.drafts {
                if !draft.is_dirty() {
                    continue;
                }
                let owner = draft.owner.session_id(session).to_owned();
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
                .or_else(|| ui.restored_reason_owners.get(perm_id).cloned())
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
        for (owner, (drafts, reasons)) in by_owner {
            let key = (base.to_owned(), workspace.to_owned(), owner);
            let existing = self.entries.entry(key.clone()).or_default();
            // A switch changes which owner is "Session". Carry the location with
            // edited IDs even through a second switch before any row has loaded.
            if key.2 != "global" {
                for id in drafts.keys().map(|(id, _)| id).chain(reasons.keys()) {
                    if let Some(dir) = ui
                        .directory
                        .as_ref()
                        .filter(|_| key.2 == session)
                        .or_else(|| ui.external_request_dirs.get(id))
                    {
                        existing.directories.insert(id.clone(), dir.clone());
                    }
                }
            }
            existing.drafts.extend(drafts);
            existing.reasons.extend(reasons);
            existing.reasons.shrink_to_fit();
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
        session: &str,
    ) -> Option<(RestoredDrafts, HashMap<String, TextEdit>)> {
        let matching_keys: Vec<_> = self
            .entries
            .keys()
            .filter(|(b, ws, _)| b == base && ws == workspace)
            .cloned()
            .collect();
        if matching_keys.is_empty() {
            return None;
        }
        let mut drafts = RestoredDrafts::default();
        let mut reasons = HashMap::new();
        for key in matching_keys {
            self.order.retain(|existing| existing != &key);
            if let Some(mut saved) = self.entries.remove(&key) {
                drafts.directories.extend(saved.directories);
                drafts
                    .reason_owners
                    .extend(saved.reasons.keys().map(|id| (id.clone(), key.2.clone())));
                // Session is relative to the destination; global locations stay exact.
                if key.2 != "global" && !saved.drafts.is_empty() {
                    let owner = std::sync::Arc::new(if key.2 == session {
                        FormOwner::Session
                    } else {
                        FormOwner::OtherSession(key.2)
                    });
                    for draft in saved.drafts.values_mut() {
                        draft.owner = owner.clone();
                    }
                }
                drafts.fields.extend(saved.drafts);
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

    /// Removes a session's drafts on one server; another server can reuse the same IDs.
    pub(crate) fn remove_session_on(&mut self, base: &str, workspace: &str, session: &str) {
        self.entries
            .retain(|(b, ws, ses), _| !(b == base && ws == workspace && ses == session));
        self.order
            .retain(|(b, ws, ses)| !(b == base && ws == workspace && ses == session));
        self.owner_hints
            .retain(|(b, ws, _), owner| !(b == base && ws == workspace && owner == session));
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

#[test]
fn restored_edits_need_their_exact_directory_or_owner() {
    use crate::agent::Handle;
    use crate::agent_api::{Form, FormsSnapshot, Permission};
    let mut child = Ui::new(Handle::test_for_session("child"));
    child.directory = Some("/repo/sub".into());
    child.test_apply_forms(vec![Form {
        id: "q".into(),
        title: "Q".into(),
        owner: FormOwner::Session,
        fields: vec![serde_json::json!({"key":"note","type":"string"})],
        tool: None,
        kind: None,
        infer_websearch: false,
    }]);
    child.apply_permissions(Some(vec![Permission {
        id: "p".into(),
        session_id: "child".into(),
        action: "read".into(),
        resources: vec![],
        message: String::new(),
        tool: None,
        diff: None,
        save: vec!["*".into()],
        can_save: true,
        supported: true,
        detail: None,
        review_v2: false,
    }]));
    let key = ("q".into(), "note".into());
    child.drafts.get_mut(&key).unwrap().edit.insert("answer");
    child.reasons.get_mut("p").unwrap().insert("reason");
    for by_owner in [true, false] {
        let mut saved = SavedDrafts::default();
        saved.save("base", "ws", "child", &child);
        assert!(saved.take("other", "ws", "parent").is_none());
        // The same IDs deleted on another server must not lose this server's drafts.
        saved.remove_session_on("other", "ws", "child");
        let mut parent = Ui::new(Handle::test_for_session("parent"));
        let (drafts, reasons) = saved.take("base", "ws", "parent").unwrap();
        parent.restore_saved_drafts(drafts, reasons);
        let mut scan = FormsSnapshot::complete(vec![]);
        scan.external_permissions_known = true;
        scan.external_permissions_complete = true;
        scan.scanned_global_directories.push("/repo".into());
        parent.apply_forms_with_authority(Some(scan.clone()), None, false);
        parent.apply_permissions(Some(vec![]));
        assert_eq!(parent.drafts[&key].edit.text, "answer");
        assert_eq!(parent.reasons["p"].text, "reason");
        assert!(parent.navigation_blocked());
        if by_owner {
            scan.scanned_other_sessions.push("child".into());
            parent.reconcile_external_permissions("child".into(), Some(Default::default()), false);
        } else {
            scan.scanned_global_directories.push("/repo/sub".into());
        }
        parent.apply_forms_with_authority(Some(scan), None, false);
        assert!(!parent.navigation_blocked());
    }
}
