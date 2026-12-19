use crate::{catalog::Session, history::Result};
use codenomad_client::{Receiver, Sender};
use std::collections::{HashSet, VecDeque};

pub(crate) const MAX_BROWSED_SESSIONS: usize = 2_000;

#[derive(Clone, Default)]
pub(crate) struct Pages {
    pub rows: Vec<Session>,
    pub(crate) remaining: VecDeque<Location>,
}

#[derive(Clone, Default)]
pub(crate) struct Location {
    pub(crate) directory: String,
    pub(crate) cursor: Option<String>,
    pub(crate) seen: HashSet<u64>,
    pub(crate) synthetic_target: bool,
}

impl Pages {
    pub(crate) fn keep(&mut self, rows: Vec<Session>, ids: &mut HashSet<String>) -> bool {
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

pub(crate) struct LinkedReply {
    pub(crate) pages: Pages,
    pub(crate) complete: bool,
    pub(crate) target_verified: bool,
    pub(crate) unauthorized: bool,
}

pub(crate) type LinkedJob = (String, u64, Sender<()>, Receiver<Result<LinkedReply>>);

#[derive(Default)]
pub(crate) struct Linked {
    pub rows: Vec<Session>,
    pub pages: Option<Pages>,
    pub(crate) job: Option<LinkedJob>,
    pub failed: bool,
    pub(crate) force_reload: bool,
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
