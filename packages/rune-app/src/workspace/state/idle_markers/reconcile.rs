mod agent;
mod coverage;
mod deferred;
#[cfg(test)]
mod tests;

pub(super) use deferred::{publish_deferred, share_with_parent};

use super::super::catalogue::families::exact_key;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

// Directory scans and targeted owner reads can complete in either order.
// Consume each source independently, before the next change to the dock's ID set.
#[derive(Default)]
pub(super) struct CoverageCursor {
    directories: u64,
    owners: u64,
    departures: u64,
}

// A scan is evidence even on a newly opened tab with no previous markers.
// Only exact session/directory coverage may be used outside the reading tab.
#[derive(Default)]
pub(super) struct PendingRead {
    form: bool,
    excluded: String,
    complete: Option<u64>,
    sessions: HashMap<String, u64>,
    directories: HashMap<(bool, String), u64>,
    present: HashMap<String, HashSet<String>>,
    // A departure coalesced with an earlier scan may already have removed its IDs.
    departed: HashMap<String, u64>,
}

impl PendingRead {
    fn directory_stamp(&self, dir: &str) -> Option<u64> {
        self.directories.get(&exact_key(dir)?).copied()
    }

    fn include(&mut self, sid: &str, id: &str) {
        self.present
            .entry(sid.into())
            .or_default()
            .insert(id.into());
    }

    fn coverage(&self, sid: &str, id: &str, directory: Option<&str>, local: bool) -> Option<u64> {
        if self.present.get(sid).is_some_and(|ids| ids.contains(id)) {
            return None;
        }
        let session = self.sessions.get(sid).copied();
        if !sid.is_empty() && sid == self.excluded {
            return session;
        }
        session
            .max(match directory {
                Some(dir) => self.directory_stamp(dir),
                None if local => self.complete,
                None => None,
            })
            .filter(|at| self.departed.get(sid).is_none_or(|left| at > left))
    }
}

// Empty queues need only the newest stamp per scope. Keep two of the 32
// slots for those summaries; reads with exceptions keep their shared ID sets.
#[derive(Default)]
pub(super) struct ReadHistory {
    empty: [PendingRead; 2],
    reads: VecDeque<Arc<PendingRead>>,
    expired: [u64; 2],
}

impl ReadHistory {
    fn remember(&mut self, read: &Arc<PendingRead>) -> u64 {
        const MAX_READS: usize = 32;
        self.reads.push_back(Arc::clone(read));
        if self.reads.len() + self.empty.len() <= MAX_READS {
            return 0;
        }
        if let Some(index) = self.reads.iter().position(|old| {
            let summary = &self.empty[old.form as usize];
            old.present.is_empty()
                && old.departed.is_empty()
                && (old.excluded.is_empty() || old.directories.is_empty())
                && summary.sessions.len()
                    + summary.directories.len()
                    + old.sessions.len()
                    + old.directories.len()
                    <= super::MAX_TRACKED_SESSIONS
        }) {
            let old = self.reads.remove(index).unwrap();
            let summary = &mut self.empty[old.form as usize];
            for (key, stamp) in &old.sessions {
                let at = summary.sessions.entry(key.clone()).or_default();
                *at = (*at).max(*stamp);
            }
            for (key, stamp) in &old.directories {
                let at = summary.directories.entry(key.clone()).or_default();
                *at = (*at).max(*stamp);
            }
            return 0;
        }
        // Never accept a first delivery that could contradict discarded evidence.
        let old = self.reads.pop_front().unwrap();
        let latest = old
            .sessions
            .values()
            .chain(old.directories.values())
            .copied()
            .max()
            .unwrap_or_default();
        let floor = &mut self.expired[old.form as usize];
        *floor = (*floor).max(latest);
        latest
    }
}

// A restored child can close before the parent's worktree inventory arrives.
// Only retain the request identity and placement, never a visible session marker.
pub(super) struct DeferredRequest {
    pub(super) server: String,
    project: Option<String>,
    parent_root: (bool, String),
    unverified_root: Option<(bool, String)>,
    pub(super) session: String,
    directory: String,
    pub(super) observed: u64,
}
