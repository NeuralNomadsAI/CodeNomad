use super::super::{source_text::lf, store::Draft};
use super::{Editor, Error, Intent, Pending, Reader, SavedPosition, disk_text, lock, version};
use codenomad_client::{Receiver, TryRecvError};
use rune::TextEdit;

impl Editor {
    pub fn changed(&mut self, scope: u64) {
        if scope != self.scope || !self.active {
            return;
        }
        if let (Some(key), Some(shared)) = (&self.key, &self.draft) {
            {
                let mut draft = lock(shared);
                if self.revision != draft.revision || (draft.original.is_none() && !draft.recovered)
                {
                    self.edit = TextEdit::new(&draft.text);
                    self.revision = draft.revision;
                    return;
                }
                draft.text = lf(&self.edit.text);
                draft.revision += 1;
                self.revision = draft.revision;
            }
            self.store.sync_saved(key, self.saved_key.as_ref(), shared);
        }
    }

    pub(super) fn cancel_check(&mut self) {
        let id = match std::mem::replace(&mut self.intent, Intent::Idle) {
            Intent::Checking { id, .. } | Intent::Overwrite { id, .. } | Intent::Discard(id) => id,
            _ => return,
        };
        if let Some(shared) = &self.draft {
            let mut draft = lock(shared);
            if draft.pending == Some(Pending::Check(id)) {
                draft.pending = None;
            }
        }
    }

    pub(super) fn ready(&self, reader: &Reader) -> bool {
        self.active
            && self.online
            && self.key.as_ref().is_some_and(|key| {
                reader.target().is_some_and(|target| {
                    target.directory == key.directory
                        && target.path == key.path
                        && target.session == self.backend.session
                })
            })
    }

    pub fn refresh(&mut self, scope: u64, reader: &mut Reader) {
        if scope != self.scope || !self.ready(reader) || self.pending() {
            return;
        }
        self.read_project();
        let Some(shared) = &self.draft else { return };
        let mut draft = lock(shared);
        if draft.dirty() {
            let id = self.store.next();
            draft.pending = Some(Pending::Check(id));
            self.intent = Intent::Discard(id);
        } else {
            self.intent = Intent::Refreshing(reader.reread());
        }
    }

    pub fn confirm(&mut self, id: u64, accepted: bool, reader: &mut Reader) {
        if !self.ready(reader) || self.confirmation().is_none_or(|prompt| prompt.id != id) {
            return;
        }
        let intent = std::mem::replace(&mut self.intent, Intent::Idle);
        let Some(shared) = self.draft.clone() else {
            return;
        };
        let mut draft = lock(&shared);
        if draft.pending != Some(Pending::Check(id)) {
            return;
        }
        draft.pending = None;
        if !accepted {
            return;
        }
        match intent {
            Intent::Overwrite { text, version, .. } => {
                drop(draft);
                self.write(id, text, version, reader);
            }
            Intent::Discard(_) => {
                draft.original = None;
                draft.version = None;
                draft.recovered = false;
                draft.text.clear();
                draft.revision += 1;
                draft.uncertain = None;
                draft.error = None;
                self.edit = TextEdit::new("");
                drop(draft);
                if let Some(key) = &self.key {
                    self.store.sync_saved(key, self.saved_key.as_ref(), &shared);
                }
                self.intent = Intent::Refreshing(reader.reread());
            }
            _ => {}
        }
    }

    pub fn poll(&mut self, reader: &mut Reader) -> bool {
        let mut changed = false;
        if let (Some(preview), Some(key)) = (&mut self.preview, &self.key)
            && preview.take_invalidation()
        {
            // A peer may have completed an entire save between polls. Retire
            // both an outstanding GET and any receipt awaiting project resolution.
            reader.open(key.directory.clone(), key.path.clone());
            (self.wake)();
            changed = true;
        }
        match self.project_read.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => {
                self.project_read = None;
                self.project_error = result.is_err();
                changed = true;
                if let (Ok(project), Some(key)) = (result, self.key.clone()) {
                    let pending_target = self.pending_target;
                    let pending_scroll_y = self.pending_scroll_y;
                    self.close();
                    self.native_project = Some(project);
                    self.pending_target = pending_target;
                    self.pending_scroll_y = pending_scroll_y;
                    self.attach(key.directory, key.path);
                }
            }
            Some(Err(TryRecvError::Closed)) => {
                self.project_read = None;
                self.project_error = true;
                changed = true;
            }
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        if !self.ready(reader) {
            if !self.active {
                return changed;
            }
            let Some(shared) = self.draft.clone() else {
                return changed;
            };
            let draft = lock(&shared);
            return self.sync_edit_from_draft(&draft) || changed;
        }
        let Some(shared) = self.draft.clone() else {
            return changed;
        };
        let receipt = reader.receipt();
        if receipt.0 > self.receipt {
            self.receipt = receipt.0;
            changed = true;
            match std::mem::replace(&mut self.intent, Intent::Idle) {
                Intent::Checking {
                    id,
                    receipt: ticket,
                    text,
                } if receipt.0 >= ticket => self.checked(id, text, reader),
                Intent::Refreshing(ticket) if receipt.0 >= ticket => self.adopt(reader, true),
                intent => {
                    self.intent = intent;
                    self.adopt(reader, false);
                }
            }
        }
        let draft = lock(&shared);
        changed |= self.sync_edit_from_draft(&draft);
        let has_text = draft.original.is_some() || draft.recovered;
        let observed = (draft.dirty(), draft.pending.is_some(), draft.error.clone());
        drop(draft);
        if has_text && self.position.restore_selection(&mut self.edit) {
            if self.pending_target.is_some()
                && let Some(key) = &self.key
            {
                // Restore folds while the link can still reveal its target.
                drop(self.folding(&key.path));
            }
            if self.project.is_none() || self.native_project.is_some() {
                self.pending_target = None;
                self.pending_scroll_y = None;
            }
            changed = true;
        }
        changed |= self.observed.as_ref() != Some(&observed);
        self.observed = Some(observed);
        changed
    }

    pub(super) fn sync_edit_from_draft(&mut self, draft: &Draft) -> bool {
        if self.revision == draft.revision {
            return false;
        }
        if let Some(shown) = &self.folding.get_mut().projected {
            self.position
                .viewport
                .before_projection(&shown.text, Some(&shown.lines));
        } else {
            self.position
                .viewport
                .before_text_replacement(&self.edit.text);
        }
        let live_selection = self
            .position
            .viewport
            .mounted()
            .then(|| SavedPosition::capture(&self.edit, Default::default()));
        self.edit = TextEdit::new(&draft.text);
        if let Some(saved) = live_selection {
            saved.restore_selection(&mut self.edit);
        }
        self.revision = draft.revision;
        true
    }

    fn adopt(&mut self, reader: &Reader, refreshed: bool) {
        if !reader.receipt().1 {
            return;
        }
        if let (Some(preview), Some(shared)) = (reader.preview(), &self.draft) {
            let mut draft = lock(shared);
            let observed = version(preview.version.as_deref());
            if draft.recovered && draft.original.is_none() {
                let same = observed.is_some() && observed == draft.version;
                draft.original = disk_text(&preview.path, &preview.bytes);
                draft.error = (!same).then_some(Error::Conflict(
                    codenomad_client::files::WriteConflict::ChangedOnDisk,
                ));
                if same {
                    draft.recovered = false;
                }
                return;
            }
            if draft.dirty()
                && !draft.recovered
                && observed != draft.version
                && draft
                    .original
                    .as_ref()
                    .is_some_and(|original| original.wire.as_bytes() == preview.bytes)
            {
                draft.version = observed.clone();
                drop(draft);
                if let Some(key) = &self.key {
                    self.store.sync_saved(key, self.saved_key.as_ref(), shared);
                }
                return;
            }
            if draft.dirty() || draft.pending.is_some() || draft.uncertain.is_some() && !refreshed {
                return;
            }
            if let Some(text) = disk_text(&preview.path, &preview.bytes) {
                if draft.text != text.text {
                    draft.text.clone_from(&text.text);
                    draft.revision += 1;
                }
                draft.original = Some(text);
                draft.version = observed;
                draft.error = None;
            } else {
                draft.original = None;
                if !draft.text.is_empty() {
                    draft.text.clear();
                    draft.revision += 1;
                }
            }
            if draft.uncertain.take().is_some() {
                drop(draft);
                if let Some(key) = &self.key {
                    self.store.sync_saved(key, self.saved_key.as_ref(), shared);
                }
            }
        }
    }
}
