use rune::Waker;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

const MAX_RESULTS: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::settings::providers) enum Domain {
    WebSearch,
    Images,
}

struct InFlight {
    id: u64,
    workspace: String,
    waiters: HashMap<u64, Waker>,
}

#[derive(Default)]
struct Entry {
    in_flight: Option<InFlight>,
    settled_id: u64,
    results: VecDeque<(u64, bool)>,
    unseen_errors: HashSet<String>,
    #[cfg(mobile)]
    unconfirmed: HashSet<String>,
}

pub(in crate::settings::providers) struct Observation {
    pub active: bool,
    pub settled_id: u64,
    pub unseen_error: bool,
}

pub(in crate::settings::providers) struct Guard {
    domain: Domain,
    base: String,
    id: u64,
    settled: bool,
}

impl Guard {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn finish(mut self, ok: bool) {
        self.settled = true;
        complete(self.domain, &self.base, self.id, ok);
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !self.settled {
            complete(self.domain, &self.base, self.id, false);
        }
    }
}

fn registry() -> &'static Mutex<HashMap<(Domain, String), Entry>> {
    static REGISTRY: OnceLock<Mutex<HashMap<(Domain, String), Entry>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(in crate::settings::providers) fn next_observer() -> u64 {
    next_id()
}

pub(in crate::settings::providers) fn try_begin(
    domain: Domain,
    base: &str,
    workspace: &str,
    observer: u64,
    wake: Waker,
) -> Option<Guard> {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry((domain, base.to_owned())).or_default();
    if entry.in_flight.is_some() {
        return None;
    }
    let id = next_id();
    entry.unseen_errors.remove(workspace);
    let mut waiters = HashMap::new();
    waiters.insert(observer, wake);
    entry.in_flight = Some(InFlight {
        id,
        workspace: workspace.to_owned(),
        waiters,
    });
    Some(Guard {
        domain,
        base: base.to_owned(),
        id,
        settled: false,
    })
}

pub(in crate::settings::providers) fn observe(
    domain: Domain,
    base: &str,
    workspace: &str,
    observer: u64,
    expanded: bool,
    wake: &Waker,
) -> Observation {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = map.get_mut(&(domain, base.to_owned())) else {
        return Observation {
            active: false,
            settled_id: 0,
            unseen_error: false,
        };
    };
    if let Some(active) = &mut entry.in_flight {
        active.waiters.insert(observer, wake.clone());
    }
    let unseen_error =
        expanded && entry.in_flight.is_none() && entry.unseen_errors.remove(workspace);
    Observation {
        active: entry.in_flight.is_some(),
        settled_id: entry.settled_id,
        unseen_error,
    }
}

pub(in crate::settings::providers) fn settled_status(
    domain: Domain,
    base: &str,
    id: u64,
) -> Option<bool> {
    let map = registry().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.get(&(domain, base.to_owned()))?;
    if entry
        .in_flight
        .as_ref()
        .is_some_and(|active| active.id == id)
    {
        return None;
    }
    if let Some((_, ok)) = entry.results.iter().find(|(entry_id, _)| *entry_id == id) {
        return Some(*ok);
    }
    (entry.settled_id >= id).then_some(false)
}

pub(in crate::settings::providers) fn clear_unseen_error(
    domain: Domain,
    base: &str,
    workspace: &str,
) {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = map.get_mut(&(domain, base.to_owned())) {
        entry.unseen_errors.remove(workspace);
    }
}

#[cfg(mobile)]
pub(in crate::settings::providers) fn clear_unconfirmed(
    domain: Domain,
    base: &str,
    workspace: &str,
) {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = map.get_mut(&(domain, base.to_owned())) {
        entry.unconfirmed.remove(workspace);
    }
}

#[cfg(mobile)]
pub(in crate::settings::providers) fn has_unresolved_writes() -> bool {
    let map = registry().lock().unwrap_or_else(|e| e.into_inner());
    map.values()
        .any(|entry| entry.in_flight.is_some() || !entry.unconfirmed.is_empty())
}

fn complete(domain: Domain, base: &str, id: u64, ok: bool) {
    let waiters: Vec<Waker> = {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = map.get_mut(&(domain, base.to_owned())) else {
            return;
        };
        let Some(active) = entry.in_flight.as_ref() else {
            return;
        };
        if active.id != id {
            return;
        }
        let active = entry.in_flight.take().unwrap();
        entry.settled_id = id;
        if entry.results.len() >= MAX_RESULTS {
            entry.results.pop_front();
        }
        entry.results.push_back((id, ok));
        if ok {
            entry.unseen_errors.remove(&active.workspace);
            #[cfg(mobile)]
            entry.unconfirmed.remove(&active.workspace);
        } else {
            #[cfg(mobile)]
            entry.unconfirmed.insert(active.workspace.clone());
            entry.unseen_errors.insert(active.workspace);
        }
        active.waiters.into_values().collect()
    };
    for wake in waiters {
        wake();
    }
}
