//! Per-endpoint cache of warm plugin bootstraps for pending-request snapshots.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock, Weak},
};

use crate::opencode::Endpoint;

const MAX_WARM_ENDPOINTS: usize = 16;
const MAX_WARM_BOOTSTRAPS: usize = 128;

struct EndpointWarmState {
    endpoint: Weak<Endpoint>,
    supported: Option<bool>,
    bootstraps: VecDeque<String>,
}

impl EndpointWarmState {
    fn new(endpoint: &Arc<Endpoint>) -> Self {
        Self { endpoint: Arc::downgrade(endpoint), supported: None, bootstraps: VecDeque::new() }
    }

    fn matches(&self, endpoint: &Arc<Endpoint>) -> bool {
        self.endpoint.upgrade().is_some_and(|alive| Arc::ptr_eq(&alive, endpoint))
    }
}

pub(super) struct WarmBootstrapCache {
    endpoints: Mutex<Vec<EndpointWarmState>>,
}

impl WarmBootstrapCache {
    fn new() -> Self {
        Self { endpoints: Mutex::new(Vec::new()) }
    }

    pub(super) fn is_warm(&self, endpoint: &Arc<Endpoint>, bootstrap: &str) -> bool {
        let mut guard = self.endpoints.lock().unwrap();
        guard.retain(|entry| entry.endpoint.strong_count() > 0);
        guard
            .iter()
            .find(|entry| entry.matches(endpoint))
            .is_some_and(|entry| entry.supported == Some(true) && entry.bootstraps.iter().any(|dir| dir == bootstrap))
    }

    pub(super) fn mark_supported(&self, endpoint: &Arc<Endpoint>, supported: bool, bootstrap: Option<&str>) {
        let mut guard = self.endpoints.lock().unwrap();
        guard.retain(|entry| entry.endpoint.strong_count() > 0);
        let pos = match guard.iter().position(|entry| entry.matches(endpoint)) {
            Some(pos) => pos,
            None => {
                while guard.len() >= MAX_WARM_ENDPOINTS {
                    guard.remove(0);
                }
                guard.push(EndpointWarmState::new(endpoint));
                guard.len() - 1
            }
        };
        let entry = &mut guard[pos];
        entry.supported = Some(supported);
        if !supported {
            entry.bootstraps.clear();
            return;
        }
        let Some(dir) = bootstrap else { return };
        if !entry.bootstraps.iter().any(|existing| existing == dir) {
            while entry.bootstraps.len() >= MAX_WARM_BOOTSTRAPS {
                entry.bootstraps.pop_front();
            }
            entry.bootstraps.push_back(dir.to_owned());
        }
    }

    pub(super) fn clear_warm(&self, endpoint: &Arc<Endpoint>, bootstrap: &str) {
        let mut guard = self.endpoints.lock().unwrap();
        guard.retain(|entry| entry.endpoint.strong_count() > 0);
        if let Some(entry) = guard.iter_mut().find(|entry| entry.matches(endpoint)) {
            entry.bootstraps.retain(|dir| dir != bootstrap);
        }
    }
}

static WARM_BOOTSTRAPS: OnceLock<WarmBootstrapCache> = OnceLock::new();

pub(super) fn warm_cache() -> &'static WarmBootstrapCache {
    WARM_BOOTSTRAPS.get_or_init(WarmBootstrapCache::new)
}
