//! Expiring native placement observations for the active-session display.
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use axum::http::StatusCode;

use crate::App;

use super::Endpoint;

const MAX_LOCATIONS: usize = 4096;
const PLACEMENT_LIFETIME: Duration = Duration::from_secs(30);
const MISS_LIFETIME: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Location {
    Directory(Arc<str>),
    Foreign,
    Missing,
}

#[derive(Clone)]
pub(crate) struct Placement {
    pub(crate) location: Location,
    pub(crate) expires: Instant,
}

#[derive(Default)]
pub(crate) struct Locations {
    source: Weak<Endpoint>,
    stream: (u64, &'static str),
    entries: HashMap<String, Placement>,
}

impl Locations {
    pub(crate) fn tracks(&self, endpoint: &Arc<Endpoint>) -> bool {
        self.source.ptr_eq(&Arc::downgrade(endpoint))
    }

    pub(crate) fn set_source(&mut self, endpoint: &Arc<Endpoint>, stream: (u64, &'static str)) -> bool {
        if self.tracks(endpoint) && self.stream == stream {
            return false;
        }
        self.source = Arc::downgrade(endpoint);
        self.stream = stream;
        true
    }

    pub(crate) fn invalidate(&mut self, session: Option<&str>) {
        if let Some(session) = session {
            self.entries.remove(session);
        } else {
            self.entries.clear();
        }
    }

    pub(crate) fn get(&self, endpoint: &Arc<Endpoint>, sid: &str) -> Option<Placement> {
        if !self.tracks(endpoint) {
            return None;
        }
        let entry = self.entries.get(sid)?;
        (entry.expires > Instant::now()).then(|| entry.clone())
    }

    pub(crate) fn record(&mut self, endpoint: &Arc<Endpoint>, sid: &str, location: Location, checked_at: Instant) {
        if !self.tracks(endpoint) {
            return;
        }
        let now = Instant::now();
        if self.entries.len() >= MAX_LOCATIONS && !self.entries.contains_key(sid) {
            self.entries.retain(|_, entry| entry.expires > now);
            if self.entries.len() >= MAX_LOCATIONS
                && let Some(key) = self.entries.keys().next().cloned()
            {
                self.entries.remove(&key);
            }
        }
        let expires = if location == Location::Missing { now + MISS_LIFETIME } else { checked_at + PLACEMENT_LIFETIME };
        self.entries.insert(sid.to_owned(), Placement { location, expires });
    }

    #[cfg(test)]
    pub(crate) fn expire(&mut self, sid: &str) {
        self.entries.get_mut(sid).expect("placement was warmed").expires = Instant::now();
    }
}

/// The active-list worker bounds concurrency. A placement change fences each individual read.
pub(crate) async fn lookup(app: &App, endpoint: &Arc<Endpoint>, sid: &str, observed: u64) -> Option<Location> {
    {
        let tracker = app.session_placement.lock().unwrap();
        if tracker.changed(observed, sid) || !tracker.locations.tracks(endpoint) {
            return None;
        }
        if let Some(placement) = tracker.locations.get(endpoint, sid) {
            return Some(placement.location);
        }
    }
    let checked_at = Instant::now();
    let reply = tokio::select! {
        _ = app.native.wait_retired(endpoint) => return None,
        result = crate::automation::diagnostics::suppress(super::session_location_at(app, endpoint, sid)) => result,
    };
    let location = match reply {
        Ok(Some(dir)) => Location::Directory(Arc::from(dir)),
        Ok(None) => Location::Foreign,
        Err((StatusCode::NOT_FOUND, _)) => Location::Missing,
        Err(_) => return None,
    };
    let mut tracker = app.session_placement.lock().unwrap();
    if tracker.changed(observed, sid) || !tracker.locations.tracks(endpoint) || !app.native.current(endpoint) {
        return None;
    }
    tracker.locations.record(endpoint, sid, location.clone(), checked_at);
    Some(location)
}
