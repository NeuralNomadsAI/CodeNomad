//! Native placement observations shared by event routing and the active-session display.
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use axum::http::StatusCode;
use futures_util::future::{BoxFuture, FutureExt, Shared as Flight};
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::{App, Shared};

use super::Endpoint;

const MAX_LOCATIONS: usize = 4096;
const MAX_LOOKUPS: usize = 256;
const HINT_LIFETIME: Duration = Duration::from_secs(2);
const MISS_LIFETIME: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Location {
    Directory(Arc<str>),
    Foreign,
    Missing,
}

impl Location {
    pub(crate) fn from_native(value: &Value) -> Option<Self> {
        if value.get("workspaceID").is_some() {
            Some(Self::Foreign)
        } else {
            value["directory"].as_str().filter(|dir| !dir.is_empty()).map(|dir| Self::Directory(Arc::from(dir)))
        }
    }
}

struct Entry {
    location: Location,
    verified: bool,
    expires: Option<Instant>,
}

type Lookup = Flight<BoxFuture<'static, Option<Location>>>;

pub(crate) struct Locations {
    source: Weak<Endpoint>,
    entries: HashMap<String, Entry>,
    lookups: HashMap<String, (u64, Lookup)>,
    next: u64,
    slots: Arc<Semaphore>,
}

impl Default for Locations {
    fn default() -> Self {
        Self {
            source: Weak::new(),
            entries: HashMap::new(),
            lookups: HashMap::new(),
            next: 0,
            slots: Arc::new(Semaphore::new(8)),
        }
    }
}

impl Locations {
    pub(crate) fn tracks(&self, endpoint: &Arc<Endpoint>) -> bool {
        self.source.ptr_eq(&Arc::downgrade(endpoint))
    }

    pub(crate) fn source(&mut self, endpoint: Option<&Arc<Endpoint>>) {
        self.source = endpoint.map(Arc::downgrade).unwrap_or_default();
    }

    pub(crate) fn invalidate(&mut self, session: Option<&str>) {
        if let Some(session) = session {
            self.entries.remove(session);
            self.lookups.remove(session);
        } else {
            self.entries.clear();
            self.lookups.clear();
        }
    }

    pub(crate) fn get(&self, endpoint: &Arc<Endpoint>, sid: &str, verified: bool) -> Option<Location> {
        if !self.tracks(endpoint) {
            return None;
        }
        let entry = self.entries.get(sid)?;
        ((!verified || entry.verified) && entry.expires.is_none_or(|t| t > Instant::now()))
            .then(|| entry.location.clone())
    }

    pub(crate) fn record(&mut self, endpoint: &Arc<Endpoint>, sid: &str, location: Location, verified: bool) {
        if !self.tracks(endpoint) || !verified && self.get(endpoint, sid, true).is_some() {
            return;
        }
        if self.entries.len() >= MAX_LOCATIONS && !self.entries.contains_key(sid) {
            self.entries.retain(|_, entry| entry.expires.is_none_or(|deadline| deadline > Instant::now()));
            if self.entries.len() >= MAX_LOCATIONS
                && let Some(key) = self.entries.keys().next().cloned()
            {
                self.entries.remove(&key);
            }
        }
        let expires = if location == Location::Missing {
            Some(Instant::now() + MISS_LIFETIME)
        } else if !verified {
            Some(Instant::now() + HINT_LIFETIME)
        } else {
            None
        };
        self.entries.insert(sid.to_owned(), Entry { location, verified, expires });
    }
}

/// Join an exact native read across the active list and routing. A changed placement revokes
/// the result, including when a queued lookup has yet to obtain a network slot.
pub(crate) async fn lookup(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    sid: &str,
    verified: bool,
    observed: u64,
) -> Option<Location> {
    let flight = {
        let mut tracker = app.session_placement.lock().unwrap();
        if tracker.changed(observed, sid) {
            return None;
        }
        let revision = tracker.revision();
        let locations = &mut tracker.locations;
        if let Some(location) = locations.get(endpoint, sid, verified) {
            return Some(location);
        }
        if let Some((_, lookup)) = locations.lookups.get(sid) {
            lookup.clone()
        } else {
            if locations.lookups.len() >= MAX_LOOKUPS {
                return None;
            }
            locations.next = locations.next.wrapping_add(1);
            let nonce = locations.next;
            let (app, endpoint, sid, slots) =
                (Arc::downgrade(app), endpoint.clone(), sid.to_owned(), locations.slots.clone());
            let key = sid.clone();
            let (send, receive) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let Some(app) = app.upgrade() else { return };
                let result = read(&app, &endpoint, &sid, revision, &slots).await;
                let mut tracker = app.session_placement.lock().unwrap();
                if tracker.locations.lookups.get(&sid).is_some_and(|(id, _)| *id == nonce) {
                    tracker.locations.lookups.remove(&sid);
                }
                if !app.native.current(&endpoint) || tracker.changed(revision, &sid) {
                    return;
                }
                if let Some(location) = &result {
                    tracker.locations.record(&endpoint, &sid, location.clone(), true);
                }
                let _ = send.send(result);
            });
            let flight = async move { receive.await.ok().flatten() }.boxed().shared();
            locations.lookups.insert(key, (nonce, flight.clone()));
            flight
        }
    };
    let result = flight.await;
    let tracker = app.session_placement.lock().unwrap();
    (!tracker.changed(observed, sid) && app.native.current(endpoint)).then_some(result).flatten()
}

async fn read(app: &App, endpoint: &Arc<Endpoint>, sid: &str, revision: u64, slots: &Semaphore) -> Option<Location> {
    let _slot = tokio::select! {
        _ = app.native.wait_retired(endpoint) => return None,
        slot = slots.acquire() => slot.ok()?,
    };
    if !app.native.current(endpoint) || app.session_placement.lock().unwrap().changed(revision, sid) {
        return None;
    }
    match crate::automation::diagnostics::suppress(super::session_location_at(app, endpoint, sid)).await {
        Ok(Some(dir)) => Some(Location::Directory(Arc::from(dir))),
        Ok(None) => Some(Location::Foreign),
        Err((StatusCode::NOT_FOUND, _)) => Some(Location::Missing),
        Err(_) => None,
    }
}
