//! The whole texts the reader holds, each read again when the map says it may have changed.
use crate::platform::{
    self,
    reads::{self, Reads},
};
use codenomad_client::{
    Receiver, Sender, TryRecvError, Wake,
    backend::Backend,
    bounded,
    history::Result,
    missions::{ContentOutcome, ContentSelector, utf16_len},
};
use std::collections::{HashMap, HashSet};

pub(super) const MAX_BODY_CACHE_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_WHOLE_BODY_UNITS: u64 = (MAX_BODY_CACHE_BYTES / 2) as u64;
const MAX_RETAINED_BODIES: usize = 128;

pub(crate) type BodyKey = (String, String, ContentSelector);

/// What the latest map says of a text: another value means the text held may be out of date.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Version {
    /// When its owner last changed: the Mission, the step, or the result was written.
    pub at: u64,
    /// Results of the step; zero elsewhere.
    pub results: u64,
    /// Announced length; zero when the map gives none.
    pub characters: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum BodyStatus {
    #[default]
    Loading,
    Ready,
    Missing,
    TooLarge,
    Error,
}

/// A shown `text` stays while it is read again, and under a failure.
#[derive(Clone, Copy)]
pub(crate) struct BodyView<'a> {
    pub status: BodyStatus,
    pub text: Option<&'a str>,
}

struct Held {
    text: String,
    revision: u64,
    bytes: usize,
}

struct BodyFlight {
    version: Version,
    revision: u64,
    cancel: Sender<()>,
    inbox: Receiver<Result<ContentOutcome>>,
}

#[derive(Default)]
struct BodyEntry {
    status: BodyStatus,
    held: Option<Held>,
    /// The version the last answer was asked for.
    read: Option<Version>,
    /// The Mission revision at which a read failed or found nothing: a newer one tries again.
    failed: Option<u64>,
    flight: Option<BodyFlight>,
    last_used: u64,
}

impl BodyEntry {
    fn cancel(&mut self) {
        if let Some(flight) = self.flight.take() {
            flight.cancel.close();
        }
    }

    fn read_again(&mut self) {
        self.cancel();
        self.read = None;
        self.failed = None;
    }

    fn bytes(&self) -> usize {
        self.held.as_ref().map_or(0, |held| held.bytes)
    }

    fn due(&self, version: Version, revision: u64) -> bool {
        self.flight.is_none()
            && (self.read != Some(version) || self.failed.is_some_and(|at| revision > at))
    }

    fn refuse(&mut self) {
        self.held = None;
        self.status = BodyStatus::TooLarge;
    }

    fn settle(&mut self, flight: BodyFlight, outcome: Option<Result<ContentOutcome>>) {
        self.read = Some(flight.version);
        self.failed = Some(flight.revision);
        match outcome {
            Some(Ok(ContentOutcome::Text { revision, text })) => {
                self.failed = None;
                self.status = BodyStatus::Ready;
                // Never an older text over a newer one.
                if self
                    .held
                    .as_ref()
                    .is_some_and(|held| held.revision > revision)
                {
                    return;
                }
                let bytes = text.len().max(utf16_len(&text).saturating_mul(2));
                if bytes > MAX_BODY_CACHE_BYTES {
                    self.refuse();
                } else {
                    self.held = Some(Held {
                        text,
                        revision,
                        bytes,
                    });
                }
            }
            Some(Ok(ContentOutcome::Missing)) => {
                self.held = None;
                self.status = BodyStatus::Missing;
            }
            _ => self.status = BodyStatus::Error,
        }
    }
}

#[derive(Default)]
pub(super) struct BodyCache {
    entries: HashMap<BodyKey, BodyEntry>,
    use_clock: u64,
    auth_expired: Option<Backend>,
}

impl BodyCache {
    pub(super) fn retained_bytes(&self) -> usize {
        self.entries
            .values()
            .fold(0usize, |total, entry| total.saturating_add(entry.bytes()))
    }

    pub(super) fn evict_all(&mut self) -> usize {
        let before = self.retained_bytes();
        self.cancel_all_flights();
        self.entries.clear();
        before
    }

    pub(super) fn evict_mission(&mut self, mission_id: &str) {
        self.entries.retain(|(_, mid, _), entry| {
            if mid == mission_id {
                entry.cancel();
                false
            } else {
                true
            }
        });
    }

    #[cfg(test)]
    pub(super) fn fixture_insert_body(&mut self, key: BodyKey, text: String) {
        let bytes = text.len().max(utf16_len(&text) * 2);
        self.entries.insert(
            key,
            BodyEntry {
                status: BodyStatus::Ready,
                held: Some(Held {
                    text,
                    revision: 1,
                    bytes,
                }),
                ..BodyEntry::default()
            },
        );
    }

    pub(super) fn cancel_all_flights(&mut self) {
        for entry in self.entries.values_mut() {
            entry.cancel();
        }
    }

    pub(super) fn invalidate_all(&mut self) {
        for entry in self.entries.values_mut() {
            entry.read_again();
        }
    }

    pub(super) fn retry(&mut self, key: &BodyKey) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.read_again();
            entry.status = if entry.held.is_some() {
                BodyStatus::Ready
            } else {
                BodyStatus::Loading
            };
        }
    }

    pub(super) fn take_auth_expired(&mut self) -> Option<Backend> {
        self.auth_expired.take()
    }

    pub(super) fn body_view(&self, key: &BodyKey) -> BodyView<'_> {
        self.entries.get(key).map_or(
            BodyView {
                status: BodyStatus::Loading,
                text: None,
            },
            |entry| BodyView {
                status: entry.status,
                text: entry.held.as_ref().map(|held| held.text.as_str()),
            },
        )
    }

    pub(super) fn poll_flights(&mut self, backend: &Backend) -> bool {
        let mut changed = false;
        for entry in self.entries.values_mut() {
            let Some(flight) = &entry.flight else {
                continue;
            };
            let outcome = match flight.inbox.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(TryRecvError::Closed) => None,
                Err(TryRecvError::Empty) => continue,
            };
            if matches!(outcome, Some(Ok(ContentOutcome::AuthExpired))) {
                self.auth_expired = Some(backend.clone());
            }
            if let Some(flight) = entry.flight.take() {
                entry.settle(flight, outcome);
                changed = true;
            }
        }
        changed
    }

    pub(super) fn drive(
        &mut self,
        backend: &Backend,
        revision: u64,
        demands: Vec<(BodyKey, Version)>,
        reads: &Reads,
        wake: &Wake,
    ) -> bool {
        let mut changed = false;
        let active: HashSet<BodyKey> = demands.iter().map(|(key, _)| key.clone()).collect();
        for (key, entry) in &mut self.entries {
            if !active.contains(key) {
                entry.cancel();
            }
        }

        for (key, version) in demands {
            self.use_clock = self.use_clock.wrapping_add(1);
            let entry = self.entries.entry(key.clone()).or_default();
            entry.last_used = self.use_clock;
            if !entry.due(version, revision) {
                continue;
            }
            changed = true;
            if version.characters > MAX_WHOLE_BODY_UNITS {
                entry.refuse();
                entry.read = Some(version);
                entry.failed = None;
                continue;
            }
            entry.status = if entry.held.is_some() {
                BodyStatus::Ready
            } else {
                BodyStatus::Loading
            };
            let (cancel, cancelled) = bounded(1);
            let (out, inbox) = bounded(1);
            entry.flight = Some(BodyFlight {
                version,
                revision,
                cancel,
                inbox,
            });
            let backend = backend.clone();
            let reads = reads.clone();
            let wake = wake.clone();
            let (_, mission, selector) = key;
            platform::spawn(async move {
                let Some(permit) = reads.preview(&cancelled).await else {
                    return;
                };
                let outcome =
                    reads::cancellable(&cancelled, backend.mission_text(&mission, &selector)).await;
                drop(permit);
                if let Some(outcome) = outcome
                    && out.send(outcome).await.is_ok()
                {
                    wake();
                }
            });
        }

        self.evict_unused(&active);
        changed
    }

    pub(super) fn evict_unused(&mut self, active: &HashSet<BodyKey>) {
        let mut total_bytes = self.retained_bytes();
        while self.entries.len() > MAX_RETAINED_BODIES || total_bytes > MAX_BODY_CACHE_BYTES {
            let victim = self
                .entries
                .iter()
                .filter(|(k, e)| !active.contains(*k) && e.flight.is_none())
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            let Some(victim) = victim else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim) {
                total_bytes = total_bytes.saturating_sub(removed.bytes());
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn key() -> BodyKey {
        (
            "proj_1".to_owned(),
            "msn_1".to_owned(),
            ContentSelector::mission("objective"),
        )
    }

    fn flight(inbox: Receiver<Result<ContentOutcome>>) -> BodyFlight {
        BodyFlight {
            version: Version::default(),
            revision: 1,
            cancel: bounded(1).0,
            inbox,
        }
    }

    #[test]
    fn poll_flights_clears_flight_and_marks_error_when_channel_closes() {
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let (out, inbox) = bounded(1);
        let mut cache = BodyCache::default();
        cache.entries.insert(
            key(),
            BodyEntry {
                flight: Some(flight(inbox)),
                ..BodyEntry::default()
            },
        );
        assert!(!cache.poll_flights(&backend));
        assert!(cache.entries[&key()].flight.is_some());
        assert_eq!(cache.entries[&key()].status, BodyStatus::Loading);

        drop(out);
        assert!(cache.poll_flights(&backend));
        let entry = &cache.entries[&key()];
        assert!(entry.flight.is_none());
        assert_eq!(entry.status, BodyStatus::Error);
    }

    #[test]
    fn an_older_answer_or_a_failure_never_replaces_the_shown_text() {
        let mut entry = BodyEntry::default();
        let answer = |revision, text: &str| {
            Some(Ok(ContentOutcome::Text {
                revision,
                text: text.into(),
            }))
        };
        for outcome in [answer(5, "newer"), answer(4, "older"), None] {
            entry.settle(flight(bounded(1).1), outcome);
            assert_eq!(entry.held.as_ref().unwrap().text, "newer");
        }
        assert_eq!(entry.status, BodyStatus::Error);
    }
}
