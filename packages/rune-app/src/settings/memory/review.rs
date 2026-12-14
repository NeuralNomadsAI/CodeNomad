use super::{El, Layout, chrome, col, layout, t};
use crate::{
    platform,
    settings::{ServerOwner, providers::Target},
};
use codenomad_client::{
    Receiver, Sender,
    backend::Backend,
    bounded,
    settings::memory::{self, Entry, List, Scope},
};
use rune::text;
use rune_theme_codenomad::{Space, TextRole, info_trigger};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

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

impl Review {
    pub fn revoke_authority(&self) {
        self.authority.fetch_add(1, Ordering::SeqCst);
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.enabled_token.fetch_add(1, Ordering::SeqCst);
    }

    pub fn revoke_cleanup_disable(&mut self) {
        self.enabled_token.fetch_add(1, Ordering::SeqCst);
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.tidy = None;
        self.cleanup = None;
        self.mark_active_tidy_interrupted();
    }

    fn mark_active_tidy_interrupted(&mut self) {
        for slot in 0..2 {
            if matches!(self.tidy_state[slot], TidyState::Active(_)) {
                self.tidy_state[slot] = TidyState::Failed;
            }
        }
    }

    pub fn begin_visit(&mut self) {
        self.seen.begin_visit();
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.tidy_state = [TidyState::Idle; 2];
    }

    pub fn on_authentication_required(&mut self) {
        self.unverified = true;
        self.epoch = self.epoch.wrapping_add(1);
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.flight = None;
        if let Some((edit, _, _)) = self.pending.take() {
            self.write_result = Some((edit, EntryWriteOutcome::Refused(UNAVAILABLE)));
        }
        self.tidy = None;
        self.cleanup = None;
        self.mark_active_tidy_interrupted();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn bind_seen(&mut self, store: Option<crate::platform::storage::Store>) {
        self.seen.bind(store);
    }

    #[cfg(mobile)]
    pub fn has_seen_store(&self) -> bool {
        self.seen.has_store()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn take_seen_store(&mut self) -> Option<crate::platform::storage::Store> {
        self.seen.take_store()
    }
    pub fn active_scope(&self, project: Option<&Target>) -> Scope {
        self.scope(project)
    }

    fn scope(&self, project: Option<&Target>) -> Scope {
        self.scope.unwrap_or(if project.is_some() {
            Scope::Project
        } else {
            Scope::Global
        })
    }

    pub fn suspend(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.scope_open = false;
        self.tidy_help_open = false;
        self.key = None;
        self.snapshot = None;
        self.entry_times.clear();
        self.flight = None;
        self.failed = None;
        if let Some((edit, _, _)) = self.pending.take() {
            self.write_result = Some((
                edit,
                EntryWriteOutcome::Refused("settings.memory.error.conflict"),
            ));
        }
        self.tidy = None;
        self.cleanup = None;
        self.mark_active_tidy_interrupted();
    }

    #[cfg(any(test, feature = "test-support"))]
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

    #[cfg(any(test, feature = "test-support"))]
    fn set_snapshot(&mut self, list: List) {
        self.entry_times = parse_entry_times(&list);
        self.snapshot = Some(list);
    }

    pub fn dismiss_overlay(&mut self) -> bool {
        let closed = self.scope_open || self.tidy_help_open;
        self.scope_open = false;
        self.tidy_help_open = false;
        closed
    }

    pub fn invalidate(&mut self) {
        self.refresh = true;
    }

    pub fn action(
        &mut self,
        action: Action,
        project: Option<&Target>,
        prefs_authority: &Arc<AtomicU64>,
    ) {
        match action {
            Action::ToggleScopePicker => {
                if !self.writing() {
                    self.scope_open = !self.scope_open;
                    self.tidy_help_open = false;
                }
            }
            Action::CloseScopePicker => {
                self.scope_open = false;
            }
            Action::ToggleTidyHelp => {
                self.tidy_help_open = !self.tidy_help_open;
                self.scope_open = false;
            }
            Action::Fold => {
                self.scope_open = false;
                self.tidy_help_open = false;
                self.expanded = !self.expanded;
                if let Some((key, list)) = self.key.as_ref().zip(self.snapshot.as_ref()) {
                    self.seen.observe(key.owner.seen_key(), list, self.expanded);
                }
            }
            Action::Scope(scope)
                if scope != self.scope(project)
                    && (scope != Scope::Project || project.is_some()) =>
            {
                self.suspend();
                self.scope = Some(scope);
            }
            Action::Scope(_) => {
                self.scope_open = false;
            }
            Action::Retry => self.invalidate(),
            Action::Write(edit, fields)
                if !self.writing()
                    && self.writable(&edit)
                    && (edit.key.scope == Scope::Global
                        || self.location == project.map(location_stamp)) =>
            {
                let admitted_gen = prefs_authority.load(Ordering::SeqCst);
                self.write_result = None;
                self.pending = Some((edit, fields, admitted_gen));
            }
            Action::Tidy => self.tidy = self.cleanup_intent(project, prefs_authority),
            Action::ConfirmTidy(expected, accept) if self.tidy.as_ref() == Some(&expected) => {
                let intent = self.tidy.take();
                // Consume consent before publishing; a second activation cannot start this run.
                if accept && intent == self.cleanup_intent(project, prefs_authority) {
                    if let Some(ref confirmed) = intent {
                        self.tidy_state[scope_slot(confirmed.scope)] =
                            TidyState::Active(confirmed.cleanup_token_gen);
                    }
                    self.cleanup = intent;
                }
            }
            _ => {}
        }
    }

    fn can_tidy(&self, project: Option<&Target>) -> bool {
        let Some(list) = self.snapshot.as_ref() else {
            return false;
        };
        let Some(key) = self.key.as_ref() else {
            return false;
        };
        if !project.is_some_and(Target::online) || self.location != project.map(location_stamp) {
            return false;
        }
        !self.unverified
            && !self.refresh
            && self.tidy_state[scope_slot(key.scope)] == TidyState::Idle
            && !self.writing()
            && self.flight.is_none()
            && self.failed.is_none()
            && list.cleanup_writable
            && list.cleanup_directory.is_some()
            && list.entries.iter().any(|entry| !entry.flagged)
    }

    fn cleanup_intent(
        &self,
        project: Option<&Target>,
        prefs_authority: &Arc<AtomicU64>,
    ) -> Option<cleanup::Intent> {
        if !self.can_tidy(project) {
            return None;
        }
        let list = self.snapshot.as_ref()?;
        let key = self.key.as_ref()?;
        let (workspace, session) = project.filter(|p| p.online())?.location();
        let directory = list.cleanup_directory.clone()?;
        Some(cleanup::Intent {
            epoch: self.epoch,
            connection: key.owner.client_id().to_owned(),
            workspace: workspace.into(),
            session: session.map(str::to_owned),
            directory,
            scope: key.scope,
            namespace: list.scope_key.clone(),
            authority: prefs_authority.clone(),
            authority_gen: prefs_authority.load(Ordering::SeqCst),
            cleanup_token: self.cleanup_token.clone(),
            cleanup_token_gen: self.cleanup_token.load(Ordering::SeqCst),
            enabled_token: self.enabled_token.clone(),
            enabled_token_gen: self.enabled_token.load(Ordering::SeqCst),
        })
    }

    pub fn take_cleanup(&mut self) -> Option<cleanup::Intent> {
        self.cleanup.take()
    }
    pub fn cleanup_current(&self, intent: &cleanup::Intent) -> bool {
        !self.unverified
            && Arc::ptr_eq(&self.cleanup_token, &intent.cleanup_token)
            && self.tidy_state[scope_slot(intent.scope)]
                == TidyState::Active(intent.cleanup_token_gen)
            && self.epoch == intent.epoch
            && intent.token_valid()
            && self.snapshot.as_ref().is_some_and(|list| {
                list.scope_key == intent.namespace
                    && list.cleanup_directory.as_ref() == Some(&intent.directory)
            })
            && self.key.as_ref().is_some_and(|key| {
                key.owner.client_id() == intent.connection
                    && key.scope == intent.scope
                    && key.context.as_ref().is_some_and(|(workspace, session)| {
                        *workspace == intent.workspace && *session == intent.session
                    })
            })
    }
    pub fn cleanup_prompting(&mut self, intent: &cleanup::Intent) {
        let slot = scope_slot(intent.scope);
        if Arc::ptr_eq(&self.cleanup_token, &intent.cleanup_token)
            && self.tidy_state[slot] == TidyState::Active(intent.cleanup_token_gen)
        {
            self.tidy_state[slot] = TidyState::Prompting(intent.cleanup_token_gen);
        }
    }
    pub fn cleanup_failed(&mut self, intent: &cleanup::Intent) {
        let slot = scope_slot(intent.scope);
        if Arc::ptr_eq(&self.cleanup_token, &intent.cleanup_token)
            && matches!(
                self.tidy_state[slot],
                TidyState::Active(token) | TidyState::Prompting(token)
                    if token == intent.cleanup_token_gen
            )
        {
            self.tidy_state[slot] = TidyState::Failed;
        }
    }
    pub fn cleanup_succeeded(&mut self, intent: &cleanup::Intent) {
        let slot = scope_slot(intent.scope);
        if Arc::ptr_eq(&self.cleanup_token, &intent.cleanup_token)
            && self.tidy_state[slot] == TidyState::Prompting(intent.cleanup_token_gen)
        {
            self.tidy_state[slot] = TidyState::Succeeded;
        }
    }

    pub fn cleanup_confirmation<S: 'static>(
        &self,
        apply: impl Fn(&mut S, Action) -> bool + 'static,
    ) -> Option<El> {
        let intent = self.tidy.clone()?;
        let scope = t(if intent.scope == Scope::Global {
            "settings.memory.global"
        } else {
            "settings.memory.project"
        });
        Some(rune_theme_codenomad::document_reader::editor::confirmation(
            layout::dark(),
            &t("settings.memory.tidyConfirm").replace("{scope}", scope),
            t("settings.memory.cancel"),
            t("settings.memory.tidy"),
            move |s, accept, _| {
                apply(s, Action::ConfirmTidy(intent.clone(), accept));
            },
        ))
    }

    #[cfg(test)]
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

    pub fn is_current(&self, edit: &Edit) -> bool {
        self.key
            .as_ref()
            .is_some_and(|key| key.same_target(&edit.key))
            && self.snapshot.as_ref().is_some_and(|list| {
                list.scope_key == edit.namespace
                    && list.entries.iter().any(|entry| {
                        entry.id == edit.entry.id && entry.revision == edit.entry.revision
                    })
            })
    }
    pub fn failed(&self) -> Option<&'static str> {
        self.failed
    }

    pub fn loading(&self) -> bool {
        self.flight.is_some() || self.refresh
    }

    pub fn writable(&self, edit: &Edit) -> bool {
        self.is_current(edit)
            && !self.unverified
            && !self.refresh
            && self.failed.is_none()
            && self.flight.is_none()
            && self.snapshot.as_ref().is_some_and(|list| {
                edit.key.scope == Scope::Global || list.cleanup_directory.is_some()
            })
    }

    pub fn cancel_cleanup_confirmation(&mut self) -> bool {
        self.tidy.take().is_some()
    }

    pub fn writing(&self) -> bool {
        self.pending.is_some() || self.write.is_some()
    }

    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub fn has_unconfirmed_write(&self) -> bool {
        self.writing() || !self.unconfirmed_writes.is_empty()
    }

    #[cfg(any(mobile, test))]
    pub fn acknowledge_unconfirmed_write(&mut self) {
        self.unconfirmed_writes.clear();
    }

    pub fn write_result(&self, edit: &Edit) -> Option<Result<(), &'static str>> {
        self.write_result
            .as_ref()
            .filter(|(sent, _)| {
                sent.key.same_target(&edit.key)
                    && sent.namespace == edit.namespace
                    && sent.entry.id == edit.entry.id
                    && sent.entry.revision == edit.entry.revision
            })
            .map(|(_, result)| match result {
                EntryWriteOutcome::Confirmed => Ok(()),
                EntryWriteOutcome::Refused(error) | EntryWriteOutcome::Uncertain(error) => {
                    Err(*error)
                }
            })
    }

    pub fn reconciling(&self) -> bool {
        self.flight.is_some()
            && matches!(
                self.write_result,
                Some((_, EntryWriteOutcome::Uncertain(_)))
            )
    }

    pub fn poll_write(&mut self) -> bool {
        let Some(reply) = &self.write else {
            return false;
        };
        let outcome = match reply.try_recv() {
            Ok(outcome) => outcome,
            Err(_) if reply.is_closed() => EntryWriteOutcome::Uncertain(UNAVAILABLE),
            Err(_) => return false,
        };
        self.write = None;
        if let Some((edit, submitted)) = self.writing.take() {
            if !matches!(outcome, EntryWriteOutcome::Refused(_)) {
                self.unconfirmed_writes.retain(|u| !u.matches(&edit));
            }
            if matches!(outcome, EntryWriteOutcome::Uncertain(_)) {
                self.unconfirmed_writes.push(UnconfirmedEntryWrite {
                    key: edit.key.clone(),
                    namespace: edit.namespace.clone(),
                    entry_id: edit.entry.id.clone(),
                    prior_revision: edit.entry.revision.clone(),
                    submitted,
                });
            }
            self.write_result = Some((edit, outcome));
        }
        self.invalidate();
        true
    }

    pub fn poll(
        &mut self,
        backend: Option<&Backend>,
        project: Option<&Target>,
        transport_lost: bool,
        prefs_authority: &Arc<AtomicU64>,
        main: &Option<rune::Waker>,
        window: &Option<rune::Waker>,
    ) -> bool {
        let scope = self.scope(project);
        if backend.is_some() && project.is_some() {
            self.scope.get_or_insert(scope);
        }
        let next_key = backend
            .filter(|_| scope == Scope::Global || project.is_some())
            .map(|backend| Key {
                owner: ServerOwner::from_backend(backend),
                scope,
                context: project.map(|target| {
                    let (workspace, session) = target.location();
                    (workspace.to_owned(), session.map(str::to_owned))
                }),
            });
        let target_offline = scope == Scope::Project && !project.is_some_and(Target::online);
        let was_unverified = self.unverified;
        self.unverified = transport_lost
            || target_offline
            || backend.is_some_and(|b| !ServerOwner::backend_verified(b));
        let mut changed =
            (was_unverified != self.unverified) | self.seen.poll(window.as_ref().or(main.as_ref()));
        let location = backend.and(project).map(location_stamp);
        let moved = std::mem::replace(&mut self.location, location) != location;
        match (&mut self.key, next_key) {
            (Some(current), Some(next)) if current.same_target(&next) => {
                if let Some(backend) = backend
                    && (current.owner.adopt_same_server(backend) || moved)
                {
                    // Keep the draft read-only until the new connection or Location is verified.
                    self.authority.fetch_add(1, Ordering::SeqCst);
                    self.epoch = self.epoch.wrapping_add(1);
                    self.cleanup_token.fetch_add(1, Ordering::SeqCst);
                    self.flight = None;
                    self.failed = None;
                    if let Some((edit, _, _)) = self.pending.take() {
                        self.write_result = Some((edit, EntryWriteOutcome::Refused(UNAVAILABLE)));
                    }
                    self.tidy = None;
                    self.cleanup = None;
                    self.mark_active_tidy_interrupted();
                    self.invalidate();
                    changed = true;
                }
            }
            (None, None) => {}
            (_, next) => {
                let switching_owner = self
                    .key
                    .as_ref()
                    .zip(next.as_ref())
                    .is_some_and(|(old, new)| !old.owner.same_server(&new.owner));
                if switching_owner {
                    self.revoke_authority();
                    self.tidy_state = [TidyState::Idle; 2];
                    self.unconfirmed_writes.clear();
                }
                self.suspend();
                self.key = next;
                self.invalidate();
                changed = true;
            }
        }
        if self.poll_write() {
            changed = true;
        }
        let current_auth = prefs_authority.load(Ordering::SeqCst);
        if let Some((_, _, admitted_gen)) = &self.pending
            && *admitted_gen != current_auth
        {
            if let Some((edit, _, _)) = self.pending.take() {
                self.write_result = Some((edit, EntryWriteOutcome::Refused(UNAVAILABLE)));
                changed = true;
            }
        }
        if self.write.is_some() {
            return changed;
        }
        let (Some(key), Some(backend)) = (&self.key, backend) else {
            return changed;
        };
        // Never publish or start list reads or cleanup while transport, target, or attestation is
        // unverified: keep the last attested snapshot so open drafts stay visible read-only.
        if self.unverified {
            if let Some((edit, _, _)) = self.pending.take() {
                self.write_result = Some((edit, EntryWriteOutcome::Refused(UNAVAILABLE)));
                changed = true;
            }
            if self.flight.take().is_some() {
                self.invalidate();
                changed = true;
            }
            if self.tidy.take().is_some() || self.cleanup.take().is_some() {
                self.epoch = self.epoch.wrapping_add(1);
                self.cleanup_token.fetch_add(1, Ordering::SeqCst);
                self.mark_active_tidy_interrupted();
                changed = true;
            } else if !was_unverified {
                self.cleanup_token.fetch_add(1, Ordering::SeqCst);
                self.mark_active_tidy_interrupted();
            }
            if !was_unverified {
                self.invalidate();
            }
            return changed;
        }
        let current_stamp = (
            current_auth,
            backend.client.drop_generation(),
            backend.client.stream_drop_epoch(),
        );
        if let Some((flight_stamp, _, flight)) = &self.flight {
            if *flight_stamp != current_stamp {
                self.flight = None;
                self.refresh = true;
                changed = true;
            } else {
                let result = match flight.try_recv() {
                    Ok(result) => result,
                    Err(_) if flight.is_closed() => Err(UNAVAILABLE),
                    Err(_) => return changed,
                };
                self.flight = None;
                if ServerOwner::backend_verified(backend) && key.owner.same_backend_server(backend)
                {
                    self.failed = result.as_ref().err().copied();
                    if let Ok(list) = result {
                        self.seen
                            .observe(key.owner.seen_key(), &list, self.expanded);
                        self.unconfirmed_writes.retain(|u| {
                            if !u.confirmed_by(key, &list) {
                                return true;
                            }
                            if let Some((edit, result)) = &mut self.write_result
                                && matches!(result, EntryWriteOutcome::Uncertain(_))
                                && u.matches(edit)
                                && u.prior_revision == edit.entry.revision
                            {
                                *result = EntryWriteOutcome::Confirmed;
                            }
                            false
                        });
                        self.entry_times = parse_entry_times(&list);
                        self.snapshot = Some(list);
                    }
                } else {
                    self.unverified = true;
                    self.refresh = true;
                }
                changed = true;
            }
        }
        if !self.refresh
            && self.flight.is_none()
            && let Some((edit, fields, admitted_gen)) = self.pending.take()
        {
            if admitted_gen == prefs_authority.load(Ordering::SeqCst)
                && self.writable(&edit)
                && key.owner.verified_for_write(backend)
            {
                self.start_write(
                    backend,
                    project,
                    prefs_authority,
                    admitted_gen,
                    edit,
                    fields,
                    main,
                    window,
                );
            } else {
                let error = if !self.is_current(&edit) {
                    "settings.memory.error.conflict"
                } else {
                    self.failed.unwrap_or(UNAVAILABLE)
                };
                self.write_result = Some((edit, EntryWriteOutcome::Refused(error)));
            }
            return true;
        }
        if !std::mem::take(&mut self.refresh) {
            return changed;
        }
        let (hold, cancel) = bounded::<()>(1);
        let (out, input) = bounded(1);
        self.flight = Some((current_stamp, hold, input));
        let (backend, key, main, window) =
            (backend.clone(), key.clone(), main.clone(), window.clone());
        let expected_server = key.owner.server().map(str::to_owned);
        let prefs_auth = prefs_authority.clone();
        let (prefs_gen, prepared_gen, prepared_stream_epoch) = current_stamp;
        let review_auth = self.authority.clone();
        let review_gen = review_auth.load(Ordering::SeqCst);
        let project_online = project.is_some_and(Target::online);
        platform::spawn(async move {
            let still_ok = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && review_auth.load(Ordering::SeqCst) == review_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let context = key
                .context
                .as_ref()
                .filter(|_| project_online)
                .map(|(workspace, session)| (workspace.as_str(), session.as_deref()));
            let read = async {
                if !still_ok() {
                    return Err(UNAVAILABLE);
                }
                if backend.client.tracks_server_attestation()
                    && backend.attest_server().await.is_err()
                {
                    return Err(UNAVAILABLE);
                }
                if !still_ok() {
                    return Err(UNAVAILABLE);
                }
                let result = memory::list(&backend, key.scope, context)
                    .await
                    .map_err(error_key);
                if !still_ok() {
                    return Err(UNAVAILABLE);
                }
                if backend.client.tracks_server_attestation()
                    && backend.attest_server().await.is_err()
                {
                    return Err(UNAVAILABLE);
                }
                if !still_ok() {
                    return Err(UNAVAILABLE);
                }
                result
            };
            let result = platform::reads::cancellable(&cancel, read).await;
            if let Some(result) = result {
                let _ = out.send(result).await;
                for wake in [main, window].into_iter().flatten() {
                    wake();
                }
            }
        });
        true
    }

    fn start_write(
        &mut self,
        backend: &Backend,
        project: Option<&Target>,
        prefs_authority: &Arc<AtomicU64>,
        admitted_gen: u64,
        edit: Edit,
        fields: Option<Fields>,
        main: &Option<rune::Waker>,
        window: &Option<rune::Waker>,
    ) {
        use serde_json::json;
        let directory = self
            .snapshot
            .as_ref()
            .and_then(|list| list.cleanup_directory.clone());
        let location = project
            .filter(|_| edit.key.scope == Scope::Project)
            .zip(self.location)
            .and_then(|(target, (_, revision))| {
                let (workspace, session) = edit.key.context.clone()?;
                Some((
                    target.backend().client.clone(),
                    workspace,
                    session,
                    revision,
                ))
            });
        let entry_id = edit.entry.id.clone();
        let scope = edit.key.scope;
        let mut input =
            json!({"action":"delete", "id":edit.entry.id, "revision":edit.entry.revision});
        let save = fields.is_some();
        if let Some(fields) = &fields {
            input["action"] = json!("save");
            input["content"] =
                json!({"title":fields.title,"type":fields.kind.key(),"text":fields.text});
        }
        let expected_server = edit.key.owner.server().map(str::to_owned);
        let prepared_gen = backend.client.drop_generation();
        let prepared_stream_epoch = backend.client.stream_drop_epoch();
        let prefs_auth = prefs_authority.clone();
        let prefs_gen = admitted_gen;
        let review_auth = self.authority.clone();
        let review_gen = review_auth.load(Ordering::SeqCst);
        let (out, reply) = bounded(1);
        self.write_result = None;
        self.writing = Some((edit, fields));
        self.write = Some(reply);
        let (backend, main, window) = (backend.clone(), main.clone(), window.clone());
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let same_server = || {
                backend.client.drop_generation() == prepared_gen
                    && ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let still_authorized = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && review_auth.load(Ordering::SeqCst) == review_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && same_server()
                    && (scope == Scope::Global
                        || location.as_ref().is_some_and(
                            |(client, workspace, session, revision)| {
                                client.location_revision(workspace, session.as_deref()) == *revision
                            },
                        ))
            };
            #[cfg(mobile)]
            let marker_ok = if still_authorized() {
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok()
            } else {
                false
            };
            #[cfg(not(mobile))]
            let marker_ok = true;
            // Re-attest live HTTP routing right before sending the draft when attestation is
            // tracked; the server HTTP route has no server-id precondition header, so a fresh
            // /api/meta check on the same client prevents sending to a foreign profile even if
            // SSE remained attached to the old host.
            let verified = if !marker_ok || !still_authorized() {
                false
            } else if backend.client.tracks_server_attestation() {
                backend.attest_server().await.is_ok() && still_authorized()
            } else {
                true
            };
            let result = if !verified || !still_authorized() {
                EntryWriteOutcome::Refused(UNAVAILABLE)
            } else {
                let context = location
                    .as_ref()
                    .map(|(_, workspace, _, _)| (workspace.as_str(), directory.as_deref()));
                match memory::operation(&backend, scope, context, input).await {
                    Ok(ack)
                        if (save
                            && ack["id"] == entry_id
                            && ack["revision"].as_str().is_some_and(|r| r.len() == 64))
                            || (!save && ack["deleted"] == true) =>
                    {
                        if same_server()
                            && (!backend.client.tracks_server_attestation()
                                || backend.attest_server().await.is_ok())
                            && same_server()
                        {
                            EntryWriteOutcome::Confirmed
                        } else {
                            EntryWriteOutcome::Uncertain(UNAVAILABLE)
                        }
                    }
                    Ok(_) => EntryWriteOutcome::Uncertain(UNAVAILABLE),
                    Err(err) => {
                        if let Some(refused) = err.downcast_ref::<memory::Refused>() {
                            EntryWriteOutcome::Refused(refused.0)
                        } else {
                            EntryWriteOutcome::Uncertain(UNAVAILABLE)
                        }
                    }
                }
            };
            let _ = out.send(result).await;
            for wake in [main, window].into_iter().flatten() {
                wake();
            }
        });
    }

    pub fn view<S: 'static>(
        &self,
        project: Option<&Target>,
        setting_busy: bool,
        layers: &mut Vec<El>,
        open: impl Fn(&mut S, Edit) + Clone + 'static,
        act: impl Fn(&mut S, Action) + Clone + 'static,
    ) -> El {
        let scope = self.scope(project);
        let global_label = t("settings.memory.global");
        let project_label = t("settings.memory.project");
        let current_scope_label = match scope {
            Scope::Global => global_label,
            Scope::Project => project_label,
        };
        let options: Vec<&str> = if project.is_some() || scope == Scope::Project {
            vec![global_label, project_label]
        } else {
            vec![global_label]
        };
        let toggle_scope = act.clone();
        let close_scope = act.clone();
        let choose_scope = act.clone();
        let scope_picker = chrome::build_picker(
            chrome::picker("memory-scope", t("settings.memory.scope"), &options)
                .current(Some(current_scope_label))
                .disabled(self.writing())
                .open(self.scope_open && !self.writing())
                .on_toggle(move |s: &mut S| toggle_scope(s, Action::ToggleScopePicker))
                .on_close(move |s: &mut S| close_scope(s, Action::CloseScopePicker))
                .on_choose(move |s: &mut S, value, _| {
                    let chosen = if value == project_label {
                        Scope::Project
                    } else {
                        Scope::Global
                    };
                    choose_scope(s, Action::Scope(chosen));
                }),
            layers,
        );
        let tidy = act.clone();
        let toggle_tidy_help = act.clone();
        let tidy_label = t("settings.memory.tidy");
        let tidy_info = t("settings.memory.tidyInfo");
        let mut panel = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::memory_toolbar(
                scope_picker,
                chrome::memory_tidy_group(
                    chrome::secondary_action(
                        tidy_label,
                        setting_busy || !self.can_tidy(project),
                        move |s| tidy(s, Action::Tidy),
                    )
                    .key("memory-tidy-button"),
                    info_trigger::tip(tidy_label, tidy_info, self.tidy_help_open, move |s| {
                        toggle_tidy_help(s, Action::ToggleTidyHelp)
                    })
                    .key("memory-tidy-info"),
                ),
            ))
            .children(
                (self.tidy_state[scope_slot(scope)] == TidyState::Failed).then(|| {
                    rune_theme_codenomad::feedback::inline_error(t("settings.memory.tidyFailed"))
                }),
            );
        if scope == Scope::Project {
            match project {
                None => {
                    return panel.child(
                        text(t("settings.memory.noProject"))
                            .text_role(TextRole::Small)
                            .role("status"),
                    );
                }
                Some(target) if !target.online() => {
                    return panel.child(
                        text(t("settings.memory.error.unavailable"))
                            .text_role(TextRole::Small)
                            .role("status"),
                    );
                }
                _ => {}
            }
        }
        if let Some(error) = self.failed {
            let retry = act.clone();
            panel = panel.child(
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(error)))
                    .child(layout::button(
                        t("settings.memory.retry"),
                        self.flight.is_some(),
                        move |s| retry(s, Action::Retry),
                    )),
            );
        }
        let Some(list) = &self.snapshot else {
            return panel.children(self.flight.is_some().then(|| {
                text(t("settings.memory.loading"))
                    .text_role(TextRole::Small)
                    .role("status")
            }));
        };
        if list.entries.is_empty() {
            return panel.children(self.failed.is_none().then(|| {
                text(t("settings.memory.empty"))
                    .text_role(TextRole::Small)
                    .role("status")
            }));
        }
        let count = t("settings.memory.count")
            .replace("{count}", &list.entries.len().to_string())
            .replace("{limit}", &scope.limit().to_string());
        let mut a11y_label = format!("{} {count}", t("settings.memory.entries"));
        let mut badges: Vec<(&'static str, bool)> = Vec::new();
        let baseline = self
            .key
            .as_ref()
            .and_then(|key| self.seen.baseline(key.owner.seen_key(), &list.scope_key));
        if self.key.is_some() {
            let (mut has_new, mut has_modified, mut has_flagged) = (false, false, false);
            for (index, entry) in list.entries.iter().enumerate() {
                if !has_flagged && entry.flagged {
                    has_flagged = true;
                }
                if !has_new || !has_modified {
                    let (created, updated) =
                        self.entry_times.get(index).copied().unwrap_or((None, None));
                    match super::seen::Seen::badge_for_times(baseline, created, updated) {
                        Some("settings.memory.new") => has_new = true,
                        Some("settings.memory.modified") => has_modified = true,
                        _ => {}
                    }
                }
                if has_new && has_modified && has_flagged {
                    break;
                }
            }
            for (present, badge_key, warning) in [
                (has_new, "settings.memory.new", false),
                (has_modified, "settings.memory.modified", false),
                (has_flagged, "settings.memory.flagged", true),
            ] {
                if present {
                    let badge_text = t(badge_key);
                    badges.push((badge_text, warning));
                    a11y_label.push(' ');
                    a11y_label.push_str(badge_text);
                }
            }
        }
        let mut rows = col().full_width().separate(Space::Xs);
        if self.expanded {
            for (index, entry) in list.entries.iter().enumerate() {
                let Some(key) = &self.key else { break };
                let edit = Edit {
                    entry: entry.clone(),
                    key: key.clone(),
                    namespace: list.scope_key.clone(),
                };
                let read = open.clone();
                let kind = t(match entry.kind {
                    memory::Kind::Fact => "settings.memory.type.fact",
                    memory::Kind::Preference => "settings.memory.type.preference",
                    memory::Kind::Reference => "settings.memory.type.reference",
                });
                let (created, updated) =
                    self.entry_times.get(index).copied().unwrap_or((None, None));
                rows = rows.child(
                    layout::action_row()
                        .key(&entry.id)
                        .child(
                            layout::button(&entry.title, self.writing(), move |s| {
                                read(s, edit.clone())
                            })
                            .content_direction(),
                        )
                        .child(text(kind).text_role(TextRole::Small))
                        .children(
                            super::seen::Seen::badge_for_times(baseline, created, updated)
                                .map(|badge| chrome::memory_badge(t(badge), false)),
                        )
                        .children(
                            entry
                                .flagged
                                .then(|| chrome::memory_badge(t("settings.memory.flagged"), true)),
                        ),
                );
            }
        }
        panel.child(
            chrome::disclosure_with_badges(
                &a11y_label,
                &count,
                &badges,
                self.expanded,
                rows,
                move |s| act(s, Action::Fold),
            )
            .key("memory-entries-disclosure"),
        )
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
fn error_key(error: codenomad_client::history::Error) -> &'static str {
    error
        .downcast_ref::<memory::Refused>()
        .map_or(UNAVAILABLE, |error| error.0)
}

use super::cleanup;

#[cfg(test)]
mod tests {
    use super::*;
    use codenomad_client::settings::memory::{Kind, timestamp};

    fn seeded_200_review() -> Review {
        let mut review = Review::default();
        let owner = ServerOwner::fixture();
        let baseline = timestamp("2026-06-01T00:00:00Z").unwrap();
        let scope_key = "global".to_owned();
        review.scope = Some(Scope::Global);
        review.expanded = true;
        review.key = Some(Key {
            owner: owner.clone(),
            scope: Scope::Global,
            context: None,
        });
        review
            .seen
            .seed_baseline(owner.seen_key(), &scope_key, baseline);
        let entries: Vec<Entry> = (0..200)
            .map(|i| Entry {
                id: format!("entry-{i:03}"),
                title: format!("Project memory entry {i:03}"),
                kind: match i % 3 {
                    0 => Kind::Fact,
                    1 => Kind::Preference,
                    _ => Kind::Reference,
                },
                text: "Stored note body".into(),
                created: if i == 199 {
                    "2026-06-04T12:00:00Z".into()
                } else {
                    "2026-05-01T12:00:00Z".into()
                },
                updated: if i == 198 {
                    "2026-06-03T12:00:00Z".into()
                } else {
                    "2026-05-02T12:00:00Z".into()
                },
                revision: "a".repeat(64),
                flagged: i == 197,
            })
            .collect();
        review.set_snapshot(List {
            scope_key,
            observed_at: "2026-06-05T00:00:00Z".into(),
            cleanup_directory: Some("D:/CodeNomad".into()),
            cleanup_writable: true,
            entries,
        });
        review
    }

    #[test]
    fn review_view_200_entries_badges_and_timing() {
        let review = seeded_200_review();
        let list = review.snapshot.as_ref().unwrap();
        let server = review.key.as_ref().unwrap().owner.seen_key();
        let baseline = review.seen.baseline(server, &list.scope_key);
        // Cached timestamps must match Seen::badge for every entry.
        for (index, entry) in list.entries.iter().enumerate() {
            let (created, updated) = review.entry_times[index];
            assert_eq!(
                super::super::seen::Seen::badge_for_times(baseline, created, updated),
                review.seen.badge(server, list, entry)
            );
        }
        assert_eq!(review.seen.badge(server, list, &list.entries[0]), None);
        assert_eq!(
            review.seen.badge(server, list, &list.entries[198]),
            Some("settings.memory.modified")
        );
        assert_eq!(
            review.seen.badge(server, list, &list.entries[199]),
            Some("settings.memory.new")
        );
        let t0 = std::time::Instant::now();
        crate::strings::with_locale("en", || {
            for _ in 0..100 {
                let mut layers = Vec::new();
                let _el = review.view::<()>(None, false, &mut layers, |_, _| {}, |_, _| {});
            }
        });
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!("RUNE_MEMORY_VIEW_BENCH 100x200_entries={ms:.2}ms");
    }
}
