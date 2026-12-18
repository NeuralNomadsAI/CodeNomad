//! Publish root sessions independently; each linked location owns its native cursor.

mod fetch;
mod polling;
#[cfg(test)]
mod tests;

pub(super) use fetch::load;
pub(super) use polling::poll;

use crate::{catalog::Session, history::Result};
use codenomad_client::{Receiver, Sender};
use std::collections::{HashSet, VecDeque};

const MAX_BROWSED_SESSIONS: usize = 2_000;

#[derive(Clone, Default)]
pub(crate) struct Pages {
    pub rows: Vec<Session>,
    remaining: VecDeque<Location>,
}
#[derive(Clone, Default)]
struct Location {
    directory: String,
    cursor: Option<String>,
    seen: HashSet<u64>,
    synthetic_target: bool,
}
impl Pages {
    fn keep(&mut self, rows: Vec<Session>, ids: &mut HashSet<String>) -> bool {
        for row in rows {
            if ids.insert(row.id.clone()) {
                if self.rows.len() == MAX_BROWSED_SESSIONS {
                    return false;
                }
                self.rows.push(row);
            }
        }
        true
    }
}
struct LinkedReply {
    pages: Pages,
    complete: bool,
    target_verified: bool,
    unauthorized: bool,
}
type LinkedJob = (String, u64, Sender<()>, Receiver<Result<LinkedReply>>);

#[derive(Default)]
pub(crate) struct Linked {
    pub rows: Vec<Session>,
    pub pages: Option<Pages>,
    job: Option<LinkedJob>,
    pub failed: bool,
    force_reload: bool,
}
impl Linked {
    pub fn pending(&self) -> bool {
        self.job.is_some()
    }
    pub(crate) fn mark_reload(&mut self) {
        self.job = None;
        self.pages = None;
        self.force_reload = true;
    }
    pub(crate) fn replace_with_authoritative(&mut self) {
        self.job = None;
        self.rows.clear();
        self.pages = Some(Pages::default());
        self.failed = false;
        self.force_reload = false;
    }
}
