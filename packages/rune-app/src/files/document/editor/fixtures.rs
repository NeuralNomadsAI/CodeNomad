use super::{Editor, Key, SavedKey, Snapshot, Store, lock};
use rune::TextEdit;

impl Editor {
    pub fn key(&self) -> Option<&Key> {
        self.key.as_ref()
    }

    pub(crate) fn fixture_attach_shared(
        &mut self,
        store: Store,
        directory: &str,
        path: &str,
        text: &str,
    ) {
        self.store = store;
        let key = Key {
            server: "transport".into(),
            instance: self.instance.clone(),
            native_project: None,
            directory: directory.into(),
            path: path.into(),
        };
        let saved_key = SavedKey {
            server: "installation".into(),
            project: "/project".into(),
            native_project: None,
            directory: directory.into(),
            path: path.into(),
        };
        let shared = self.store.open_saved(&key, Some(&saved_key));
        {
            let mut draft = lock(&shared);
            if draft.original.is_none() {
                draft.original = Some(Snapshot::loaded(text));
                draft.text = text.into();
                draft.revision += 1;
            }
            self.revision = draft.revision;
        }
        self.edit = TextEdit::new(&lock(&shared).text);
        self.receipt = 1;
        self.key = Some(key);
        self.saved_key = Some(saved_key);
        self.draft = Some(shared);
    }

    pub(crate) fn fixture_load_clean(&mut self, text: &str) {
        let key = Key {
            server: "transport".into(),
            instance: self.instance.clone(),
            native_project: None,
            directory: "/project".into(),
            path: "clean.rs".into(),
        };
        let shared = self.store.open(&key);
        {
            let mut draft = lock(&shared);
            draft.original = Some(Snapshot::loaded(text));
            draft.text = text.into();
            draft.revision += 1;
            self.revision = draft.revision;
        }
        self.edit = TextEdit::new(text);
        self.receipt = 1;
        self.key = Some(key);
        self.draft = Some(shared);
    }

    pub(crate) fn fixture_receipt(&self) -> u64 {
        self.receipt
    }

    pub(crate) fn fixture_mark_dirty(&mut self, original: &str, edited: &str) {
        let key = Key {
            server: "transport".into(),
            instance: self.instance.clone(),
            native_project: None,
            directory: "/project".into(),
            path: "dirty.rs".into(),
        };
        let shared = self.store.open(&key);
        {
            let mut draft = lock(&shared);
            draft.original = Some(Snapshot::loaded(original));
            draft.text = edited.into();
        }
        self.store.sync(&key, &shared);
        self.key = Some(key);
        self.draft = Some(shared);
    }

    pub(crate) fn fixture_saved_key(&mut self, server: &str, project: &str) {
        if let Some(key) = &self.key {
            self.saved_key = Some(SavedKey {
                server: server.into(),
                project: project.into(),
                native_project: None,
                directory: key.directory.clone(),
                path: key.path.clone(),
            });
        }
    }

    pub(crate) fn mark_written_for_test(&mut self) {
        *lock(&self.writes) += 1;
    }
}
