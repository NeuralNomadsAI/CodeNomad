use super::cleanup;
use crate::settings::{ServerOwner, providers::Target};
use codenomad_client::{
    Receiver, Sender,
    backend::Backend,
    settings::memory::{self, Entry, List, Scope},
};
use std::sync::{Arc, atomic::AtomicU64};

mod actions;
mod sync;
mod view;

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(in crate::settings) enum Action {
    Scope(Scope),
    ToggleScopePicker,
    CloseScopePicker,
    ToggleTidyHelp,
    Fold,
    Retry,
    Write(Edit, Option<Fields>),
    Tidy,
    ConfirmTidy(cleanup::Intent, bool),
}

#[derive(Clone)]
pub(in crate::settings) struct Edit {
    pub entry: Entry,
    key: Key,
    namespace: String,
}

impl Edit {
    pub(super) fn belongs_to_backend(&self, backend: &Backend) -> bool {
        self.key.owner.same_backend_server(backend)
    }
}

#[cfg(test)]
impl Edit {
    pub(in crate::settings) fn fixture() -> Self {
        Self {
            entry: Entry {
                id: "entry".into(),
                title: "Original title".into(),
                kind: memory::Kind::Fact,
                text: "Original text".into(),
                created: "2026-01-01T00:00:00Z".into(),
                updated: "2026-01-01T00:00:00Z".into(),
                revision: "a".repeat(64),
                flagged: false,
            },
            key: Key {
                owner: ServerOwner::fixture(),
                scope: Scope::Global,
                context: None,
            },
            namespace: "global".into(),
        }
    }
}
#[derive(Clone)]
pub(in crate::settings) struct Fields {
    pub title: String,
    pub text: String,
    pub kind: memory::Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TidyState {
    Idle,
    Active(u64),
    Prompting(u64),
    Succeeded,
    Failed,
}

impl Default for TidyState {
    fn default() -> Self {
        Self::Idle
    }
}

enum EntryWriteOutcome {
    Confirmed,
    Refused(&'static str),
    Uncertain(&'static str),
}

struct UnconfirmedEntryWrite {
    key: Key,
    namespace: String,
    entry_id: String,
    prior_revision: String,
    submitted: Option<Fields>,
}

impl UnconfirmedEntryWrite {
    fn matches(&self, edit: &Edit) -> bool {
        self.key.same_target(&edit.key)
            && self.namespace == edit.namespace
            && self.entry_id == edit.entry.id
    }

    fn confirmed_by(&self, key: &Key, list: &List) -> bool {
        if !self.key.same_target(key) || self.namespace != list.scope_key {
            return false;
        }
        match &self.submitted {
            None => !list.entries.iter().any(|e| e.id == self.entry_id),
            Some(fields) => list.entries.iter().any(|e| {
                e.id == self.entry_id
                    && e.revision != self.prior_revision
                    && e.title == fields.title
                    && e.kind == fields.kind
                    && e.text == fields.text
            }),
        }
    }
}

#[derive(Default)]
pub(super) struct Review {
    scope: Option<Scope>,
    scope_open: bool,
    tidy_help_open: bool,
    expanded: bool,
    key: Option<Key>,
    location: Option<(u64, u64)>,
    snapshot: Option<List>,
    entry_times: Vec<(Option<i64>, Option<i64>)>,
    flight: Option<(
        (u64, u64, u64),
        Sender<()>,
        Receiver<Result<List, &'static str>>,
    )>,
    refresh: bool,
    failed: Option<&'static str>,
    pending: Option<(Edit, Option<Fields>, u64)>,
    write: Option<Receiver<EntryWriteOutcome>>,
    write_result: Option<(Edit, EntryWriteOutcome)>,
    unconfirmed_writes: Vec<UnconfirmedEntryWrite>,
    writing: Option<(Edit, Option<Fields>)>,
    tidy: Option<cleanup::Intent>,
    cleanup: Option<cleanup::Intent>,
    tidy_state: [TidyState; 2],
    unverified: bool,
    authority: Arc<AtomicU64>,
    cleanup_token: Arc<AtomicU64>,
    enabled_token: Arc<AtomicU64>,
    epoch: u64,
    seen: super::seen::Seen,
}

fn scope_slot(scope: Scope) -> usize {
    usize::from(scope == Scope::Project)
}

fn location_stamp(target: &Target) -> (u64, u64) {
    let (workspace, session) = target.location();
    (
        target.location_epoch(),
        target
            .backend()
            .client
            .location_revision(workspace, session),
    )
}

#[derive(Clone)]
struct Key {
    owner: ServerOwner,
    scope: Scope,
    context: Option<(String, Option<String>)>,
}

impl Key {
    fn same_target(&self, other: &Self) -> bool {
        self.owner.same_server(&other.owner)
            && self.scope == other.scope
            && self.context == other.context
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Review {
    pub fn fixture_project_badges(&mut self) {
        use codenomad_client::settings::memory::{Entry, Kind, List, Scope, timestamp};
        let baseline = timestamp("2026-06-01T00:00:00Z").unwrap_or(0);
        let owner = ServerOwner::fixture();
        self.scope = Some(Scope::Project);
        self.location = Some((0, 0));
        self.key = Some(Key {
            owner: owner.clone(),
            scope: Scope::Project,
            context: Some(("ws-bench".into(), Some("D:/CodeNomad".into()))),
        });
        self.seen
            .seed_baseline(owner.seen_key(), "project:ws-bench", baseline);
        self.set_snapshot(List {
            scope_key: "project:ws-bench".into(),
            observed_at: "2026-06-05T00:00:00Z".into(),
            cleanup_directory: Some("D:/CodeNomad".into()),
            cleanup_writable: true,
            entries: vec![
                Entry {
                    id: "mem-new".into(),
                    title: "New entry".into(),
                    kind: Kind::Fact,
                    text: "Fresh project note".into(),
                    created: "2026-06-04T12:00:00Z".into(),
                    updated: "2026-06-04T12:00:00Z".into(),
                    revision: "a".repeat(64),
                    flagged: false,
                },
                Entry {
                    id: "mem-mod".into(),
                    title: "Modified entry".into(),
                    kind: Kind::Preference,
                    text: "Updated project preference".into(),
                    created: "2026-05-01T12:00:00Z".into(),
                    updated: "2026-06-03T12:00:00Z".into(),
                    revision: "b".repeat(64),
                    flagged: false,
                },
                Entry {
                    id: "mem-flag".into(),
                    title: "Flagged entry".into(),
                    kind: Kind::Reference,
                    text: "Needs review".into(),
                    created: "2026-05-01T12:00:00Z".into(),
                    updated: "2026-05-02T12:00:00Z".into(),
                    revision: "c".repeat(64),
                    flagged: true,
                },
            ],
        });
    }

    fn set_snapshot(&mut self, list: List) {
        self.entry_times = parse_entry_times(&list);
        self.snapshot = Some(list);
    }
}

#[cfg(test)]
impl Review {
    pub(super) fn first_edit(&self) -> Option<Edit> {
        let key = self.key.as_ref()?.clone();
        let list = self.snapshot.as_ref()?;
        let entry = list.entries.first()?.clone();
        Some(Edit {
            entry,
            key,
            namespace: list.scope_key.clone(),
        })
    }
}

const UNAVAILABLE: &str = "settings.memory.error.unavailable";
fn parse_entry_times(list: &List) -> Vec<(Option<i64>, Option<i64>)> {
    list.entries
        .iter()
        .map(|entry| {
            (
                memory::timestamp(&entry.created),
                memory::timestamp(&entry.updated),
            )
        })
        .collect()
}
