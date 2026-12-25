use super::{
    Content, content,
    folding::Folding,
    source_text::Snapshot,
    store::{Error, Key, Pending, PreviewFence, SavedKey, Shared, Store, Writes, lock, version},
};
use crate::{files::reader::Reader, platform};
use codenomad_client::{Receiver, Wake, backend::Backend, bounded, catalog::Project};
use rune::TextEdit;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

#[cfg(test)]
mod fixtures;
mod lifecycle;
mod position;
mod save;
mod sync;

use lifecycle::RememberedFolds;
pub(super) use position::SavedPosition;
use position::{Position, Viewport};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Overwrite,
    Discard,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Confirmation {
    pub id: u64,
    pub decision: Decision,
}
enum Intent {
    Idle,
    Checking {
        id: u64,
        receipt: u64,
        text: Snapshot,
    },
    Overwrite {
        id: u64,
        text: Snapshot,
        version: String,
    },
    Discard(u64),
    Refreshing(u64),
}
pub struct Editor {
    backend: Backend,
    store: Store,
    writes: Writes,
    written: u64,
    preview: Option<PreviewFence>,
    instance: String,
    project: Option<Project>,
    native_project: Option<Option<String>>,
    project_read: Option<Receiver<crate::history::Result<Option<String>>>>,
    project_error: bool,
    wake: Wake,
    key: Option<Key>,
    saved_key: Option<SavedKey>,
    draft: Option<Shared>,
    intent: Intent,
    receipt: u64,
    active: bool,
    online: bool,
    observed: Option<(bool, bool, Option<Error>)>,
    scope: u64,
    revision: u64,
    edit: TextEdit,
    position: Position,
    pending_target: Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
    pending_scroll_y: Option<f32>,
    folding: RefCell<Folding>,
    remembered_folds: RefCell<VecDeque<RememberedFolds>>,
    rejected: TextEdit,
}
impl Editor {
    pub fn new(backend: Backend, store: Store, instance: String, wake: Wake) -> Self {
        let writes = store.writes(&backend.base, &instance);
        let written = *lock(&writes);
        Self {
            backend,
            store,
            writes,
            written,
            preview: None,
            instance,
            project: None,
            native_project: None,
            project_read: None,
            project_error: false,
            wake,
            key: None,
            saved_key: None,
            draft: None,
            intent: Intent::Idle,
            receipt: 0,
            active: true,
            online: false,
            observed: None,
            scope: 0,
            revision: 0,
            edit: TextEdit::new(""),
            position: Position::default(),
            pending_target: None,
            pending_scroll_y: None,
            folding: RefCell::default(),
            remembered_folds: RefCell::default(),
            rejected: TextEdit::new(""),
        }
    }
    pub fn rebind_session(&mut self, backend: &Backend) {
        let renewed = self.backend.workspace != backend.workspace
            || !self.backend.client.same_connection(&backend.client);
        self.backend = backend.clone();
        if let Some(project) = &mut self.project {
            project.id.clone_from(&backend.workspace);
        }
        // A read sent to the former server, or one it failed, is asked again.
        if renewed && (self.project_read.take().is_some() || self.project_error) {
            self.project_error = false;
            self.read_project();
        }
    }
    pub(crate) fn set_project(&mut self, project: Project) {
        self.project = Some(project);
    }
    fn read_project(&mut self) {
        if self.native_project.is_some() || self.project_read.is_some() {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let (out, input) = bounded(1);
        self.project_read = Some(input);
        let backend = self.backend.clone();
        let wake = self.wake.clone();
        platform::spawn(async move {
            let _ = out.send(backend.native_project(&project).await).await;
            wake();
        });
    }
    pub(crate) fn not_retained(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| lock(draft).not_retained)
    }
    pub fn dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| lock(draft).dirty())
    }
    pub fn pending(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| lock(draft).pending.is_some())
    }
    pub fn writing(&self) -> bool {
        self.preview.as_ref().is_some_and(PreviewFence::blocked)
    }
    pub fn take_write(&mut self) -> bool {
        let written = *lock(&self.writes);
        std::mem::replace(&mut self.written, written) != written
    }
    pub fn error(&self) -> Option<Error> {
        self.draft
            .as_ref()
            .and_then(|draft| lock(draft).error.clone())
    }
    pub(crate) fn project_error(&self) -> bool {
        self.project_error
    }
    pub fn confirmation(&self) -> Option<Confirmation> {
        match self.intent {
            Intent::Overwrite { id, .. } => Some(Confirmation {
                id,
                decision: Decision::Overwrite,
            }),
            Intent::Discard(id) => Some(Confirmation {
                id,
                decision: Decision::Discard,
            }),
            _ => None,
        }
    }
    pub fn scope(&self) -> u64 {
        self.scope
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn edit(&self) -> &TextEdit {
        &self.edit
    }
    pub(crate) fn source_viewport(&self) -> Rc<Viewport> {
        self.position.viewport.clone()
    }
    pub fn editable(&self) -> bool {
        self.active
            && (self.project.is_none() || self.native_project.is_some())
            // The server writes project files only.
            && self.key.as_ref().is_some_and(|key| {
                !codenomad_client::files::host_path(&key.directory, &key.path)
            })
            && self.draft.as_ref().is_some_and(|draft| {
                let draft = lock(draft);
                self.revision == draft.revision && (draft.original.is_some() || draft.recovered)
            })
    }
    pub fn writable(&self) -> bool {
        self.editable()
            && self.online
            && self.dirty()
            && !self.pending()
            && self
                .draft
                .as_ref()
                .is_some_and(|draft| lock(draft).original.is_some())
    }
    pub fn input(&mut self, scope: u64) -> &mut TextEdit {
        self.rejected = TextEdit::new("");
        if scope != self.scope
            || !self.active
            || self.folding.get_mut().projected.is_some()
            || self.project.is_some() && self.native_project.is_none()
            || self.draft.as_ref().is_none_or(|draft| {
                let draft = lock(draft);
                self.revision != draft.revision || (draft.original.is_none() && !draft.recovered)
            })
        {
            &mut self.rejected
        } else {
            &mut self.edit
        }
    }
}
fn disk_text(path: &str, bytes: &[u8]) -> Option<Snapshot> {
    if !matches!(content(path, bytes), Content::Text { .. }) {
        return None;
    }
    std::str::from_utf8(bytes).ok().map(Snapshot::loaded)
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
