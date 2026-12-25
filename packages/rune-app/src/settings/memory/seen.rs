#[cfg(test)]
use codenomad_client::settings::memory::Entry;
use codenomad_client::settings::memory::{List, timestamp};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Seen {
    scopes: BTreeMap<String, (i64, i64)>,
    remembered: BTreeMap<String, i64>,
    #[cfg(not(target_arch = "wasm32"))]
    store: Option<crate::platform::storage::Store>,
    #[cfg(mobile)]
    visit_id: u64,
    #[cfg(mobile)]
    needs_load: bool,
    #[cfg(mobile)]
    baseline_ready: bool,
    #[cfg(mobile)]
    deferred_observed: BTreeMap<String, (i64, i64)>,
    #[cfg(mobile)]
    pending_load: Option<(
        u64,
        codenomad_client::Receiver<Option<BTreeMap<String, i64>>>,
    )>,
}

impl Seen {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn bind(&mut self, store: Option<crate::platform::storage::Store>) {
        let newly_bound = self.store.is_none() && store.is_some();
        self.store = store;
        #[cfg(mobile)]
        if newly_bound {
            self.pending_load = None;
            self.needs_load = true;
            self.baseline_ready = false;
        }
        #[cfg(not(mobile))]
        if newly_bound
            && let Some(marks) = self
                .store
                .as_ref()
                .and_then(|store| store.memory_seen().ok())
        {
            for (key, at) in marks {
                let stored = self.remembered.entry(key).or_default();
                *stored = (*stored).max(at);
            }
        }
    }

    #[cfg(mobile)]
    pub fn has_store(&self) -> bool {
        self.store.is_some()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn store(&self) -> Option<crate::platform::storage::Store> {
        self.store.clone()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn take_store(&mut self) -> Option<crate::platform::storage::Store> {
        self.store.take()
    }

    pub fn begin_visit(&mut self) {
        self.scopes.clear();
        #[cfg(mobile)]
        {
            self.visit_id = self.visit_id.wrapping_add(1);
            for (prior, current) in self.deferred_observed.values_mut() {
                *prior = (*prior).max(*current);
                *current = 0;
            }
            self.pending_load = None;
            self.needs_load = self.store.is_some();
            self.baseline_ready = self.store.is_none();
        }
        #[cfg(all(not(target_arch = "wasm32"), not(mobile)))]
        if let Some(marks) = self
            .store
            .as_ref()
            .and_then(|store| store.memory_seen().ok())
        {
            for (key, at) in marks {
                let stored = self.remembered.entry(key).or_default();
                *stored = (*stored).max(at);
            }
        }
    }

    #[cfg(mobile)]
    fn flush_deferred_observations(&mut self, disk_marks: &BTreeMap<String, i64>) {
        let deferred = std::mem::take(&mut self.deferred_observed);
        for (key, (prior_at, current_at)) in deferred {
            let max_at = prior_at.max(current_at);
            let disk_at = disk_marks.get(&key).copied().unwrap_or(0);
            let stored = self.remembered.entry(key.clone()).or_default();
            let persisted = max_at.max(*stored).max(disk_at);
            *stored = persisted;
            if persisted > disk_at
                && let Some(store) = self.store.clone()
            {
                let key_for_write = key.clone();
                crate::platform::spawn(async move {
                    let _ = store.mark_memory_seen(key_for_write, persisted).await;
                });
            }
            let effective_prior = disk_at.max(prior_at);
            if effective_prior > 0
                && let Some((baseline, newest)) = self.scopes.get_mut(&key)
            {
                *baseline = (*baseline).max(effective_prior);
                *newest = (*newest).max(effective_prior);
            }
            if current_at > 0 {
                if self.scopes.len() >= 256 && !self.scopes.contains_key(&key) {
                    continue;
                }
                let (baseline, newest) = self
                    .scopes
                    .entry(key)
                    .or_insert((effective_prior, persisted));
                *baseline = (*baseline).max(effective_prior);
                *newest = (*newest).max(persisted);
            }
        }
    }

    pub fn poll(&mut self, wake: Option<&rune::Waker>) -> bool {
        #[cfg(mobile)]
        {
            if self.needs_load {
                self.needs_load = false;
                if let Some(store) = self.store.clone() {
                    let visit_id = self.visit_id;
                    let (out, rx) = codenomad_client::bounded(1);
                    let wake = wake.cloned();
                    self.pending_load = Some((visit_id, rx));
                    crate::platform::spawn(async move {
                        let marks = tokio::task::spawn_blocking(move || store.memory_seen().ok())
                            .await
                            .ok()
                            .flatten();
                        let _ = out.send(marks).await;
                        if let Some(wake) = wake {
                            wake();
                        }
                    });
                }
            }
            if let Some((load_visit, rx)) = &self.pending_load {
                let load_visit = *load_visit;
                match rx.try_recv() {
                    Ok(marks) => {
                        self.pending_load = None;
                        if load_visit == self.visit_id {
                            let mut changed = false;
                            let disk_marks = marks.unwrap_or_default();
                            for (key, &at) in &disk_marks {
                                let stored = self.remembered.entry(key.clone()).or_default();
                                if at > *stored {
                                    *stored = at;
                                    changed = true;
                                }
                                if let Some((baseline, newest)) = self.scopes.get_mut(key) {
                                    if at > *baseline {
                                        *baseline = at;
                                        changed = true;
                                    }
                                    if at > *newest {
                                        *newest = at;
                                    }
                                }
                            }
                            let was_ready = self.baseline_ready;
                            self.baseline_ready = true;
                            self.flush_deferred_observations(&disk_marks);
                            return changed || (!was_ready && !self.scopes.is_empty());
                        }
                    }
                    Err(codenomad_client::TryRecvError::Closed) => {
                        self.pending_load = None;
                        if load_visit == self.visit_id {
                            let was_ready = self.baseline_ready;
                            self.baseline_ready = true;
                            self.flush_deferred_observations(&BTreeMap::new());
                            return !was_ready && !self.scopes.is_empty();
                        }
                    }
                    Err(codenomad_client::TryRecvError::Empty) => {}
                }
            }
            false
        }
        #[cfg(not(mobile))]
        {
            let _ = wake;
            false
        }
    }

    pub fn observe(&mut self, server: &str, list: &List, expanded: bool) {
        let key = format!("{server}~{}", list.scope_key);
        if self.scopes.len() >= 256 && !self.scopes.contains_key(&key) {
            return;
        }
        let (baseline, newest) = self.scopes.entry(key.clone()).or_insert_with(|| {
            let stored = read_browser(&key).max(self.remembered.get(&key).copied().unwrap_or(0));
            (stored, stored)
        });
        #[cfg(mobile)]
        if !self.baseline_ready {
            if expanded && let Some(at) = timestamp(&list.observed_at) {
                let (_, current) = self.deferred_observed.entry(key).or_insert((0, 0));
                if at > *current {
                    *current = at;
                }
            }
            return;
        }
        if expanded
            && let Some(at) = timestamp(&list.observed_at)
            && at > *newest
        {
            *newest = at;
            let at = at.max(*baseline);
            self.remembered.insert(key.clone(), at);
            #[cfg(target_arch = "wasm32")]
            storage_write(&key, at);
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(store) = self.store.clone() {
                crate::platform::spawn(async move {
                    let _ = store.mark_memory_seen(key, at).await;
                });
            } else {
                #[cfg(mobile)]
                {
                    let (_, current) = self.deferred_observed.entry(key).or_insert((0, 0));
                    if at > *current {
                        *current = at;
                    }
                }
            }
        }
    }

    pub fn baseline(&self, server: &str, scope_key: &str) -> Option<i64> {
        #[cfg(mobile)]
        if !self.baseline_ready {
            return None;
        }
        let key = format!("{server}~{scope_key}");
        Some(self.scopes.get(&key).map_or(0, |(baseline, _)| *baseline))
    }

    pub fn badge_for_times(
        baseline: Option<i64>,
        created: Option<i64>,
        updated: Option<i64>,
    ) -> Option<&'static str> {
        let baseline = baseline?;
        if created.is_some_and(|at| at > baseline) {
            Some("settings.memory.new")
        } else if updated.is_some_and(|at| at > baseline) {
            Some("settings.memory.modified")
        } else {
            None
        }
    }

    #[cfg(test)]
    pub fn badge(&self, server: &str, list: &List, entry: &Entry) -> Option<&'static str> {
        Self::badge_for_times(
            self.baseline(server, &list.scope_key),
            timestamp(&entry.created),
            timestamp(&entry.updated),
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn seed_baseline(&mut self, server: &str, scope_key: &str, baseline: i64) {
        let key = format!("{server}~{scope_key}");
        self.scopes.insert(key.clone(), (baseline, baseline));
        self.remembered.insert(key, baseline);
    }
}

#[cfg(target_arch = "wasm32")]
fn read_browser(key: &str) -> i64 {
    storage()
        .and_then(|store| store.get_item(&storage_key(key)).ok().flatten())
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

#[cfg(target_arch = "wasm32")]
fn storage_write(key: &str, at: i64) {
    if let Some(store) = storage() {
        let _ = store.set_item(&storage_key(key), &at.max(read_browser(key)).to_string());
    }
}

#[cfg(target_arch = "wasm32")]
fn storage_key(key: &str) -> String {
    format!("codenomad.memory.seen.{key}")
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(not(target_arch = "wasm32"))]
fn read_browser(_: &str) -> i64 {
    0
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn native_consultation_uses_the_saved_frontier_on_each_visit() {
    use crate::platform::{self, storage::Store};
    platform::block_on(async {
        let path = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        let store = Store::open(path.clone()).await.unwrap();
        let key = "fixture~global";
        let date = "2026-06-01T00:00:00Z";
        let mut entry = super::review::Edit::fixture().entry;
        entry.created = "2026-05-01T00:00:00Z".into();
        entry.updated = date.into();
        let list = List {
            entries: vec![entry.clone()],
            scope_key: "global".into(),
            observed_at: date.into(),
            cleanup_writable: false,
            cleanup_directory: None,
        };
        let observed = timestamp(date).unwrap();
        let mut seen = Seen::default();
        seen.bind(Some(store.clone()));
        seen.begin_visit();
        #[cfg(mobile)]
        while !seen.baseline_ready {
            seen.poll(None);
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        seen.observe("fixture", &list, false);
        assert!(store.memory_seen().unwrap().is_empty());
        assert_eq!(
            seen.badge("fixture", &list, &entry),
            Some("settings.memory.new")
        );
        // Persist a consultation from another window through the same client store.
        store.mark_memory_seen(key.into(), observed).await.unwrap();
        store
            .mark_memory_seen(key.into(), observed - 1000)
            .await
            .unwrap();
        assert_eq!(store.memory_seen().unwrap().get(key), Some(&observed));
        seen.observe("fixture", &list, false);
        assert_eq!(
            seen.badge("fixture", &list, &entry),
            Some("settings.memory.new")
        );
        seen.begin_visit();
        #[cfg(mobile)]
        while !seen.baseline_ready {
            seen.poll(None);
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        seen.observe("fixture", &list, false);
        assert_eq!(seen.badge("fixture", &list, &entry), None);
        drop((seen, store));
        for file in ["memory-seen.json", "state.lock"] {
            std::fs::remove_file(path.join(file)).unwrap();
        }
        std::fs::remove_dir(path).unwrap();
    });
}
