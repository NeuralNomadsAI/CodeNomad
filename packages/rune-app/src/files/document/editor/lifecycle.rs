use super::{Editor, Folding, Key, Position, SavedKey, SavedPosition, Shared, lock};
use rune::TextEdit;
use std::{
    cell::Ref,
    hash::{Hash, Hasher},
};

pub(super) struct RememberedFolds {
    key: Key,
    stamp: u64,
    closed: Vec<bool>,
}

fn source_stamp(text: &str) -> u64 {
    let mut stamp = std::hash::DefaultHasher::new();
    text.hash(&mut stamp);
    stamp.finish()
}

impl Editor {
    pub(crate) fn has_unsaved_edits(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|shared| lock(shared).retained())
    }

    pub(crate) fn clean_retained_bytes(
        &self,
        seen_drafts: &mut std::collections::HashSet<usize>,
    ) -> usize {
        let draft_bytes = self.draft.as_ref().map_or(0, |shared| {
            // The store counts retained drafts; each tab still owns its edit and folds.
            if !seen_drafts.insert(std::sync::Arc::as_ptr(shared) as usize) {
                return 0;
            }
            let draft = lock(shared);
            if draft.retained() {
                return 0;
            }
            draft.retained_bytes()
        });
        self.edit
            .text
            .len()
            .saturating_add(draft_bytes)
            .saturating_add(self.folding.borrow().retained_bytes())
    }

    pub(crate) fn clean_evictable_bytes(&self) -> usize {
        if self.has_unsaved_edits() {
            return 0;
        }
        let draft_bytes = self.draft.as_ref().map_or(0, |shared| {
            // Only count the shared Draft buffer as evictable when no other tab shares it.
            if std::sync::Arc::strong_count(shared) > 1 {
                return 0;
            }
            lock(shared).retained_bytes()
        });
        self.edit
            .text
            .len()
            .saturating_add(draft_bytes)
            .saturating_add(self.folding.borrow().retained_bytes())
    }

    pub(crate) fn evict_clean_buffers(&mut self) -> usize {
        if self.has_unsaved_edits() {
            return 0;
        }
        let freed = self.clean_evictable_bytes();
        if freed == 0 {
            return 0;
        }
        let folding = std::mem::take(self.folding.get_mut());
        if self.position.viewport.mounted() {
            self.position = Position::new(Some(self.saved_position(&folding)));
        }
        self.edit = TextEdit::new("");
        if let Some(shared) = &self.draft {
            if std::sync::Arc::strong_count(shared) == 1 {
                let mut draft = lock(shared);
                draft.original = None;
                draft.text = String::new();
                draft.version = None;
                draft.revision += 1;
                self.revision = draft.revision;
                self.receipt = 0;
            } else {
                // Another tab shares this Draft: leave it intact and force `self.edit` to resync on return.
                let revision = lock(shared).revision;
                self.revision = revision.wrapping_sub(1);
            }
        } else {
            self.receipt = 0;
        }
        freed
    }

    pub(crate) fn folding(&self, path: &str) -> Ref<'_, Folding> {
        let text = &self.edit.text;
        let mut folding = self.folding.borrow_mut();
        folding.sync(self.revision, path, text);
        if folding.has_regions()
            && let Some(key) = &self.key
        {
            let mut remembered = self.remembered_folds.borrow_mut();
            if let Some(index) = remembered.iter().position(|saved| &saved.key == key)
                && let Some(saved) = remembered.remove(index)
                && saved.stamp == source_stamp(text)
            {
                folding.restore(&saved.closed, text, self.pending_target);
            }
        }
        drop(folding);
        self.folding.borrow()
    }

    pub(crate) fn change_folding(&mut self, line: Option<usize>, collapse: bool) {
        let text = &self.edit.text;
        let folding = self.folding.get_mut();
        if !collapse && line.is_none() && folding.projected.is_none() {
            return;
        }
        let viewport = &self.position.viewport;
        if let Some(shown) = &folding.projected {
            viewport.before_projection(&shown.text, Some(&shown.lines));
        } else {
            viewport.before_text_replacement(text);
        }
        if let Some(line) = line {
            folding.toggle(line, text);
        } else {
            folding.all(collapse, text);
        }
    }

    pub(crate) fn track_projected_selection(
        &mut self,
        generation: u64,
        anchor: usize,
        focus: usize,
    ) {
        let folding = self.folding.get_mut();
        if folding.generation() == generation
            && let Some(shown) = &folding.projected
            && let (Some(anchor), Some(focus)) =
                (shown.file_offset(anchor), shown.file_offset(focus))
        {
            self.edit.set_selection(anchor, focus);
        }
    }

    pub(crate) fn restore_source_scroll(&self) {
        self.position.viewport.arm();
    }

    pub(crate) fn set_initial_scroll_y(&mut self, y: f32) {
        if y.is_finite() && y > 0.0 {
            self.pending_scroll_y = Some(y);
            self.position = Position::new(Some(SavedPosition::for_scroll_y(y)));
        }
    }

    pub fn open_at(
        &mut self,
        directory: String,
        path: String,
        target: Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
    ) {
        self.close();
        self.pending_target = target;
        self.native_project = None;
        self.project_read = None;
        self.project_error = false;
        self.read_project();
        self.attach(directory, path);
    }

    pub(super) fn attach(&mut self, directory: String, path: String) {
        let key = Key {
            server: self.backend.base.clone(),
            instance: self.instance.clone(),
            native_project: self.native_project.clone().flatten(),
            directory,
            path,
        };
        let project = self
            .backend
            .client
            .server_identity()
            .zip(self.project.as_ref().map(|project| project.path.as_str()));
        self.preview = Some(self.store.preview_fence(&key, project));
        let saved_key = match (project, &self.native_project) {
            (Some((server, project)), Some(native_project)) => Some(SavedKey {
                server: server.into(),
                project: project.into(),
                native_project: native_project.clone(),
                directory: key.directory.clone(),
                path: key.path.clone(),
            }),
            _ => None,
        };
        let draft = if self.project.is_some() && self.native_project.is_none() {
            Shared::default()
        } else {
            self.store.open_saved(&key, saved_key.as_ref())
        };
        if saved_key.is_some() {
            self.store.sync(&key, &draft);
        }
        self.edit = TextEdit::new(&lock(&draft).text);
        self.revision = lock(&draft).revision;
        let saved = self
            .pending_target
            .map(SavedPosition::for_line_target)
            .or_else(|| self.pending_scroll_y.map(SavedPosition::for_scroll_y))
            .or_else(|| self.store.source_position(&key));
        self.position = Position::new(saved);
        self.draft = Some(draft);
        self.key = Some(key);
        self.saved_key = saved_key;
    }

    fn saved_position(&self, folding: &Folding) -> SavedPosition {
        let viewport = &self.position.viewport;
        let scroll = match &folding.projected {
            Some(shown) => viewport.saved_projection(&shown.text, Some(&shown.lines)),
            None => viewport.saved_scroll(&self.edit.text),
        };
        SavedPosition::capture(&self.edit, scroll)
    }

    pub fn close(&mut self) {
        self.cancel_check();
        let folding = std::mem::take(self.folding.get_mut());
        if let (Some(key), Some(draft)) = (&self.key, &self.draft) {
            if folding.projected.is_some() {
                let remembered = self.remembered_folds.get_mut();
                remembered.retain(|saved| &saved.key != key);
                remembered.push_front(RememberedFolds {
                    key: key.clone(),
                    stamp: source_stamp(&self.edit.text),
                    closed: folding.collapsed().to_vec(),
                });
                if remembered.len() > 5 {
                    remembered.pop_back();
                }
            }
            let has_text = {
                let draft = lock(draft);
                draft.original.is_some() || draft.recovered
            };
            if has_text
                && self.position.viewport.mounted()
                && (self.project.is_none() || self.native_project.is_some())
            {
                self.store
                    .remember_position(key.clone(), self.saved_position(&folding));
            }
            self.store.sync_saved(key, self.saved_key.as_ref(), draft);
        }
        self.key = None;
        self.saved_key = None;
        self.preview = None;
        self.draft = None;
        self.receipt = 0;
        self.observed = None;
        self.scope = self.store.next();
        self.edit = TextEdit::new("");
        self.position = Position::default();
        self.pending_target = None;
        self.pending_scroll_y = None;
    }

    pub fn activate(&mut self, active: bool) {
        if active {
            if !self.active {
                self.restore_source_scroll();
            }
            if let Some(shared) = self.draft.clone() {
                let draft = lock(&shared);
                self.sync_edit_from_draft(&draft);
            }
        }
        self.active = active;
        if !active {
            self.cancel_check();
        }
    }

    pub fn online(&mut self, online: bool) {
        self.online = online;
        if !online {
            self.cancel_check();
        }
    }
}
