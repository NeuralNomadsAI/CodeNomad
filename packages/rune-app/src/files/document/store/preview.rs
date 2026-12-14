use super::{Arc, HashMap, Key, Mutex, Store, Weak, lock};

// Reads can start before native project resolution. Share only the write fence
// at this scope; attaching a draft still requires the full resolved identity.
#[derive(Hash, PartialEq, Eq)]
enum Owner {
    Project(String, String),
    Tab(String, String),
}

#[derive(Default)]
struct Writes {
    generation: u64,
    pending: usize,
}

#[derive(Default)]
pub(super) struct Registry(HashMap<(Owner, String, String), Weak<Mutex<Writes>>>);

pub(in crate::files::document) struct PreviewFence {
    writes: Arc<Mutex<Writes>>,
    observed: u64,
}

impl Store {
    pub(in crate::files::document) fn preview_fence(
        &self,
        key: &Key,
        project: Option<(&str, &str)>,
    ) -> PreviewFence {
        let owner = match project {
            Some((server, path)) => Owner::Project(server.into(), path.into()),
            None => Owner::Tab(key.server.clone(), key.instance.clone()),
        };
        let mut store = lock(&self.0);
        let entries = &mut store.previews.0;
        entries.retain(|_, entry| entry.strong_count() > 0);
        let entry = entries
            .entry((owner, key.directory.clone(), key.path.clone()))
            .or_default();
        let writes = entry.upgrade().unwrap_or_default();
        *entry = Arc::downgrade(&writes);
        let observed = lock(&writes).generation;
        PreviewFence { writes, observed }
    }
}

impl PreviewFence {
    pub(in crate::files::document) fn begin(&mut self) -> Write {
        let mut writes = lock(&self.writes);
        writes.pending += 1;
        writes.generation = writes.generation.wrapping_add(1);
        self.observed = writes.generation;
        Write(self.writes.clone())
    }

    pub(in crate::files::document) fn blocked(&self) -> bool {
        let writes = lock(&self.writes);
        writes.pending != 0 || self.observed != writes.generation
    }

    pub(in crate::files::document) fn take_invalidation(&mut self) -> bool {
        let generation = lock(&self.writes).generation;
        std::mem::replace(&mut self.observed, generation) != generation
    }
}

pub(in crate::files::document) struct Write(Arc<Mutex<Writes>>);

impl Drop for Write {
    fn drop(&mut self) {
        lock(&self.0).pending -= 1;
    }
}
