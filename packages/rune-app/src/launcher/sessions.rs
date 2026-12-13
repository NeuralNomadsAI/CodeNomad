use super::{Backend, Instant, Launcher, Reply, Session, Sessions, State, TextEdit, Tx, bounded};
use crate::{Phase, catalog::SessionMissing};
use codenomad_client::missions::RequestIdentity;
use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
};
const MAX_SESSION_PAGES: usize = 1_000;
const MAX_SESSION_TEXT_BYTES: usize = 24 * 1024 * 1024;

struct WindowPrefetch {
    display: codenomad_client::Receiver<(String, crate::history::Page)>,
    reader: codenomad_client::Receiver<codenomad_client::backend::PrefetchedWindowOutcome>,
    fence: codenomad_client::backend::WindowFence,
}

struct FastTailPrefetch {
    response: codenomad_client::Receiver<codenomad_client::backend::PrefetchedTailPage>,
    fence: codenomad_client::backend::WindowFence,
}

pub(super) struct ColdSelection {
    id: String,
    title: String,
    stamp: codenomad_client::Receiver<(String, Option<String>)>,
    window: Option<WindowPrefetch>,
    fast_tail: Option<FastTailPrefetch>,
    warm: Option<crate::chat::session_cache::Snapshot>,
    candidate: Backend,
    fence: codenomad_client::backend::HistoryFence,
    retried: bool,
}

pub(super) struct ColdHistory {
    stamp: Option<String>,
    revert_boundary: Option<String>,
    window: Option<WindowPrefetch>,
    fast_tail: Option<FastTailPrefetch>,
    fence: codenomad_client::backend::HistoryFence,
    selection: bool,
}

pub(super) fn placement_fence(
    backend: &Backend,
    project: &crate::catalog::Project,
    session: &str,
) -> Option<codenomad_client::backend::HistoryFence> {
    Some(
        backend
            .history_selection_candidate(project, session)?
            .history_fence(),
    )
}

pub(crate) type PlacementProof = Option<(codenomad_client::backend::HistoryFence, String)>;

fn cold_from_proof(proof: PlacementProof) -> Option<ColdHistory> {
    let (fence, stamp) = proof?;
    fence.is_current().then_some(ColdHistory {
        stamp: Some(stamp),
        revert_boundary: None,
        window: None,
        fast_tail: None,
        fence,
        selection: false,
    })
}

pub(super) struct MissionNavigation {
    pub epoch: (u64, u64),
    pub session_id: String,
    pub question: Option<RequestIdentity>,
}

impl ColdSelection {
    pub(super) fn clear_warm(&mut self) {
        self.warm = None;
    }

    pub(super) fn placement_current(&self) -> bool {
        self.fence.placement_current()
    }

    pub(super) fn confirmed(self, backend: &Backend) -> Option<ColdHistory> {
        if self.id != backend.session {
            return None;
        }
        let reusable = self.fence.history_current();
        let (stamp, revert_boundary) = match self.stamp.try_recv().ok() {
            Some((stamp, revert)) if reusable => (Some(stamp), revert),
            Some((_, revert)) => (None, revert),
            None => (None, None),
        };
        Some(ColdHistory {
            stamp,
            revert_boundary,
            window: self.window.filter(|_| reusable),
            fast_tail: self.fast_tail.filter(|_| reusable),
            fence: self.fence,
            selection: true,
        })
    }
}

pub(super) fn retry_cold_selection(
    s: &mut State,
    pending: ColdSelection,
    dismiss: Option<u64>,
    ticket: Option<u64>,
    close_mission_reader: bool,
    mission_navigation: Option<MissionNavigation>,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if pending.retried {
        l.error = Some("sessionList.reload.error");
        return;
    }
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    let Some(candidate) = b.history_selection_candidate(&p, &pending.id) else {
        return;
    };
    let id = pending.id.clone();
    let (_, stamp) = bounded(1);
    l.cold_selection = Some(ColdSelection {
        id: pending.id,
        title: pending.title,
        stamp,
        window: None,
        fast_tail: None,
        warm: None,
        fence: candidate.history_fence(),
        candidate,
        retried: true,
    });
    l.selection_ticket = ticket;
    l.close_mission_reader_on_bind = close_mission_reader;
    l.mission_navigation = mission_navigation;
    l.launch_job("sessionList.reload.error", true, async move {
        let started = Instant::now();
        let (bound, session, slug) = b.bind_session_placed(&p, &id, false).await?;
        Ok(Reply::Selected(
            vec![],
            Some((bound, session.title, None, started, slug)),
            dismiss,
        ))
    });
}

pub(crate) fn pending_selection(s: &State) -> Option<(&str, &str)> {
    let l = s.screen.launcher()?;
    let selection = l.cold_selection.as_ref()?;
    (l.selection_ticket == Some(s.notifications.navigation_ticket())
        && l.pending_connection_generation == l.connection_generation
        && !l.authentication_required)
        .then_some((&selection.id, &selection.title))
}

#[cfg(test)]
pub(crate) fn fixture_pending_selection(s: &mut State, id: &str, title: &str) {
    let ticket = s.notifications.navigation_ticket();
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let candidate = l
        .connection
        .clone()
        .unwrap_or_else(|| Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let fence = candidate.history_fence();
    let (_stamp_out, stamp) = bounded(1);
    l.selection_ticket = Some(ticket);
    l.pending_connection_generation = l.connection_generation;
    l.cold_selection = Some(ColdSelection {
        id: id.into(),
        title: title.into(),
        stamp,
        window: None,
        fast_tail: None,
        warm: None,
        candidate,
        fence,
        retried: false,
    });
}

pub(crate) fn pending_warm_preview(
    s: &State,
) -> Option<(&crate::chat::session_cache::Snapshot, &Backend)> {
    if !s
        .workspace
        .as_ref()
        .is_none_or(|ui| ui.transcript_cache_readable())
    {
        return None;
    }
    let l = s.screen.launcher()?;
    let selection = l.cold_selection.as_ref()?;
    (l.selection_ticket == Some(s.notifications.navigation_ticket())
        && l.pending_connection_generation == l.connection_generation
        && !l.authentication_required
        && selection.fence.is_current())
    .then(|| {
        selection
            .warm
            .as_ref()
            .map(|snap| (snap, &selection.candidate))
    })
    .flatten()
}

pub(crate) fn clear_pending_warm_preview(s: &mut State, session_id: Option<&str>) {
    if let Some(l) = s.screen.launcher_mut()
        && let Some(selection) = l.cold_selection.as_mut()
        && session_id.is_none_or(|id| selection.id == id)
    {
        selection.clear_warm();
    }
}

fn cursor_hash(cursor: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    cursor.hash(&mut hash);
    hash.finish()
}

/// Collect session IDs that must survive non-deletion refreshes: the active session,
/// every favorite session, and every observed ancestor of those sessions.
pub(crate) fn protected_session_ids(s: &State) -> HashSet<String> {
    let active = crate::workspace::active_session(s).map(str::to_owned);
    let mut protected = crate::shell::session_actions::favorite_ids(s);
    if let Some(active_id) = active.as_ref() {
        protected.insert(active_id.clone());
    }
    if let Some(l) = s.screen.launcher()
        && let (Some(backend), Some(project)) = (&l.connection, &l.project)
    {
        protected.retain(|id| {
            active.as_deref() == Some(id.as_str()) || !backend.is_session_archived(project, id)
        });
        let seeds: Vec<String> = protected.iter().cloned().collect();
        for seed in seeds {
            let mut cursor = seed;
            for _ in 0..64 {
                let Some(parent) = backend.session_parent_id(project, &cursor) else {
                    break;
                };
                if !protected.insert(parent.clone()) {
                    break;
                }
                cursor = parent;
            }
        }
    }
    protected
}

/// Merge preserved protected rows (favorites / active session) into `rows` in O(N + K log K)
/// using a single family-activity snapshot (unarchived descendant `latestUpdated`), avoiding
/// quadratic per-row locking and staying consistent with `catalogue::families::project`.
fn merge_protected_by_activity(
    rows: &mut Vec<Session>,
    protected_rows: Vec<Session>,
    backend: Option<&Backend>,
    project: Option<&crate::catalog::Project>,
) {
    if protected_rows.is_empty() {
        return;
    }
    let Some((backend, project)) = backend.zip(project) else {
        rows.extend(protected_rows);
        return;
    };
    let activity = backend.cached_session_activity_map(project);
    let mut known: Vec<(u64, Session)> = Vec::new();
    let mut unknown: Vec<Session> = Vec::new();
    for row in protected_rows {
        let updated = activity.get(&row.id).copied().unwrap_or(0);
        if updated > 0 {
            known.push((updated, row));
        } else {
            unknown.push(row);
        }
    }
    if known.is_empty() {
        rows.extend(unknown);
        return;
    }
    known.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.id.cmp(&a.1.id)));
    let existing = std::mem::take(rows);
    let mut merged = Vec::with_capacity(existing.len() + known.len() + unknown.len());
    let mut known_iter = known.into_iter().peekable();
    for row in existing {
        let row_updated = activity.get(&row.id).copied().unwrap_or(0);
        if row_updated > 0 {
            while let Some((k_updated, k_row)) = known_iter.peek() {
                if *k_updated > row_updated
                    || (*k_updated == row_updated && k_row.id.as_str() > row.id.as_str())
                {
                    merged.push(known_iter.next().unwrap().1);
                } else {
                    break;
                }
            }
        }
        merged.push(row);
    }
    merged.extend(known_iter.map(|(_, row)| row));
    merged.extend(unknown);
    *rows = merged;
}

fn insert_opened_by_activity(
    rows: &mut Vec<Session>,
    row: Session,
    backend: Option<&Backend>,
    project: Option<&crate::catalog::Project>,
) {
    let Some((backend, project)) = backend.zip(project) else {
        rows.insert(0, row);
        return;
    };
    let activity = backend.cached_session_activity_map(project);
    let updated = activity.get(&row.id).copied().unwrap_or(0);
    if updated == 0 {
        rows.insert(0, row);
        return;
    }
    if let Some(pos) = rows.iter().position(|existing| {
        let existing_updated = activity.get(&existing.id).copied().unwrap_or(0);
        existing_updated > 0
            && (existing_updated < updated
                || (existing_updated == updated && existing.id.as_str() < row.id.as_str()))
    }) {
        rows.insert(pos, row);
    } else {
        rows.push(row);
    }
}

impl Launcher {
    #[cfg(test)]
    pub(super) fn apply_directory_refresh(&mut self, page: Sessions, selected: Option<&str>) {
        self.apply_directory_refresh_preserving(page, selected, &HashSet::new());
    }

    pub(crate) fn apply_directory_refresh_preserving(
        &mut self,
        page: Sessions,
        selected: Option<&str>,
        protected: &HashSet<String>,
    ) {
        if self.creation_uncertain_linked.is_none() {
            self.creation_uncertain = false;
        }
        self.listed_sessions = page.rows.iter().map(|row| row.id.clone()).collect();
        self.next = None;
        self.consumed_cursors.clear();
        self.listing_epoch = self.listing_epoch.wrapping_add(1);
        // The first folder page cannot decide which linked sessions disappeared.
        self.apply_passive_listing_preserving(page, selected, protected, false, false, false);
    }

    pub(super) fn consume_cursor(&mut self, cursor: &str) {
        self.consumed_cursors.insert(cursor_hash(cursor));
    }

    pub(crate) fn can_page(&self) -> bool {
        let bytes: usize = self
            .sessions
            .iter()
            .map(|row| row.id.len() + row.title.len())
            .sum();
        bytes < MAX_SESSION_TEXT_BYTES
            && self.next.as_ref().is_some_and(|next| {
                self.consumed_cursors.len() + 1 < MAX_SESSION_PAGES
                    && !self.consumed_cursors.contains(&cursor_hash(next))
            })
    }

    #[cfg(test)]
    pub(crate) fn apply_passive_listing(
        &mut self,
        page: Sessions,
        selected: Option<&str>,
        authoritative: bool,
        includes_linked: bool,
        reset_cursor: bool,
    ) {
        self.apply_passive_listing_preserving(
            page,
            selected,
            &HashSet::new(),
            authoritative,
            includes_linked,
            reset_cursor,
        );
    }

    pub(crate) fn apply_passive_listing_preserving(
        &mut self,
        mut page: Sessions,
        selected: Option<&str>,
        protected: &HashSet<String>,
        authoritative: bool,
        includes_linked: bool,
        reset_cursor: bool,
    ) {
        if includes_linked && self.creation_uncertain_linked.is_some() {
            self.creation_uncertain = false;
            self.creation_uncertain_linked = None;
            if self.error == Some("rune.create_error") {
                self.error = None;
            }
        }
        let complete = page.next.is_none() && authoritative;
        let listed: HashSet<_> = page.rows.iter().map(|row| row.id.clone()).collect();
        let published = Instant::now();
        for id in &listed {
            self.visits.verified(id, published);
        }
        let mut bytes: usize = page
            .rows
            .iter()
            .map(|row| row.id.len() + row.title.len())
            .sum();
        let mut preserved_protected = Vec::new();
        for row in self.sessions.drain(..) {
            if listed.contains(&row.id) {
                continue;
            }
            let is_protected = selected == Some(row.id.as_str()) || protected.contains(&row.id);
            if complete && !is_protected {
                continue;
            }
            let row_bytes = row.id.len() + row.title.len();
            if !is_protected && bytes.saturating_add(row_bytes) > MAX_SESSION_TEXT_BYTES {
                continue;
            }
            bytes = bytes.saturating_add(row_bytes);
            if is_protected {
                preserved_protected.push(row);
            } else {
                page.rows.push(row);
            }
        }
        merge_protected_by_activity(
            &mut page.rows,
            preserved_protected,
            self.connection.as_ref(),
            self.project.as_ref(),
        );
        self.sessions = page.rows;
        self.bump_sessions_revision();
        self.visits.observe_listing(&listed);
        let root_page = authoritative || !includes_linked;
        if root_page && (reset_cursor || self.next.is_none() && page.next.is_some() || complete) {
            self.listed_sessions = listed;
            self.next = page.next;
            self.consumed_cursors.clear();
            self.listing_epoch = self.listing_epoch.wrapping_add(1);
        }
        if complete && includes_linked {
            self.linked.replace_with_authoritative();
        }
        if complete {
            self.check_omitted_visits();
        }
    }

    pub(super) fn apply_listing(&mut self, page: Sessions, more: bool, selected: Option<&str>) {
        self.apply_listing_preserving(page, more, selected, &HashSet::new());
    }

    pub(super) fn apply_listing_preserving(
        &mut self,
        mut page: Sessions,
        more: bool,
        selected: Option<&str>,
        protected: &HashSet<String>,
    ) {
        let listed: HashSet<_> = page.rows.iter().map(|row| row.id.clone()).collect();
        let published = Instant::now();
        for id in &listed {
            self.visits.verified(id, published);
        }
        if more {
            self.listed_sessions.extend(listed);
            let mut known: HashSet<_> = self.sessions.iter().map(|row| row.id.clone()).collect();
            self.sessions.extend(
                page.rows
                    .into_iter()
                    .filter(|row| known.insert(row.id.clone())),
            );
        } else {
            self.consumed_cursors.clear();
            self.listing_epoch = self.listing_epoch.wrapping_add(1);
            if self.creation_uncertain_linked.is_none() {
                self.creation_uncertain = false;
            }
            let preserved_protected: Vec<Session> = self
                .sessions
                .iter()
                .filter(|old| {
                    let is_protected =
                        Some(old.id.as_str()) == selected || protected.contains(&old.id);
                    is_protected && !listed.contains(&old.id)
                })
                .cloned()
                .collect();
            merge_protected_by_activity(
                &mut page.rows,
                preserved_protected,
                self.connection.as_ref(),
                self.project.as_ref(),
            );
            self.sessions = page.rows;
            self.listed_sessions = listed;
        }
        self.visits.observe_listing(&self.listed_sessions);
        self.next = page.next;
        self.bump_sessions_revision();
    }

    pub(crate) fn apply_background_page(
        &mut self,
        cursor: &str,
        page: Sessions,
        selected: Option<&str>,
    ) -> HashSet<String> {
        let listed_ids: HashSet<String> = page.rows.iter().map(|row| row.id.clone()).collect();
        self.consume_cursor(cursor);
        self.apply_listing(page, true, selected);
        if self.next.is_none() {
            self.check_omitted_visits();
        }
        listed_ids
    }

    pub(super) fn listed_visits_not_seen(&self) -> Vec<String> {
        self.visits
            .listed_ids()
            .filter(|id| !self.listed_sessions.contains(*id))
            .map(str::to_owned)
            .collect()
    }

    pub(super) fn check_omitted_visits(&mut self) {
        self.visits.cancel_checks();
        let (Some(backend), Some(project)) = (self.connection.clone(), self.project.clone()) else {
            return;
        };
        let ids = self.listed_visits_not_seen();
        if ids.is_empty() {
            return;
        }
        let (out, checks) = bounded(ids.len());
        self.visits.start_checks(&ids, checks);
        let wake = self.wake.clone();
        // Results belong to the listing; dropping its receiver cancels the worker.
        crate::platform::spawn(async move {
            backend
                .confirm_missing_sessions(&project, ids, out, || wake())
                .await;
            wake();
        });
    }
}

pub fn list(s: &mut State, more: bool) {
    if !more {
        super::retry_detached_reconcile(s);
    }
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    if !more && l.projects_stale {
        super::connection::start_projects_refresh(l);
    }
    if !more && l.show_search && !l.search.text.trim().is_empty() {
        l.search_results = Default::default();
    }
    if l.pending {
        return;
    }
    if more && !l.can_page() {
        return;
    }
    l.listing = true;
    let cursor = if more { l.next.clone() } else { None };
    l.job("rune.list_error", async move {
        Ok(Reply::Listed(
            p.id.clone(),
            b.sessions(&p, cursor.as_deref()).await?,
            cursor,
        ))
    });
}
pub fn create_blank(s: &mut State) {
    if !can_change_session(s) || crate::git::placement_unconfirmed(s) {
        return;
    }
    let dismiss = s.shell.floating_sessions();
    let target = crate::git::session_directory(s);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.creation_uncertain {
        return;
    }
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    s.notifications.supersede_navigation();
    let ticket = s.notifications.navigation_ticket();
    crate::timeline::search::cancel_destination(s);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    // A create request is never automatically retried. Refresh reconciles a lost response.
    l.job("rune.create_error", async move {
        let directory = match target {
            crate::git::SessionDirectory::Root => p.path.clone(),
            crate::git::SessionDirectory::ResolveSession(session_id) => {
                match b.session_directory(&p, &session_id).await {
                    Ok(directory) => directory,
                    Err(_) => return Ok(Reply::CreatePrecheckFailed),
                }
            }
        };
        let linked = !codenomad_client::same_server_path(&p.path, &directory);
        let default_model = b.default_model(&p, Some(&directory)).await;
        let session = match b
            .create_untitled_session_with_model(&p, &directory, default_model.as_ref())
            .await
        {
            Ok(session) => session,
            Err(error) if error.is::<codenomad_client::catalog::CreateRejected>() => {
                return Ok(Reply::CreateRejected);
            }
            Err(_) if linked => return Ok(Reply::CreateUncertainLinked(directory)),
            Err(error) => return Err(error),
        };
        let fence = placement_fence(&b, &p, &session.id);
        match b
            .bind_created_history_selection(&p, &session.id, &directory)
            .await
        {
            Ok((backend, _, slug, stamp)) => Ok(Reply::Created(
                backend,
                session.title,
                slug,
                String::new(),
                dismiss,
                Some(ticket),
                fence.map(|fence| (fence, stamp)),
            )),
            Err(_) => Ok(Reply::CreatedUnbound(session, String::new())),
        }
    });
}
pub fn create(s: &mut State, _: &mut Tx) {
    if !can_change_session(s) {
        return;
    }
    let dismiss = s.shell.floating_sessions();
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.creation_uncertain || l.title.text.trim().is_empty() {
        return;
    }
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    let title = l.title.text.clone();
    s.notifications.supersede_navigation();
    let ticket = s.notifications.navigation_ticket();
    crate::timeline::search::cancel_destination(s);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    // A create request is never automatically retried. Refresh reconciles a lost response.
    l.job("rune.create_error", async move {
        let default_model = b.default_model(&p, None).await;
        let session = match b
            .create_session_with_model(&p, &title, default_model.as_ref())
            .await
        {
            Ok(session) => session,
            Err(error) if error.is::<codenomad_client::catalog::CreateRejected>() => {
                return Ok(Reply::CreateRejected);
            }
            Err(error) => return Err(error),
        };
        let fence = placement_fence(&b, &p, &session.id);
        match b.bind_history_selection(&p, &session.id, true).await {
            Ok((backend, _, slug, stamp)) => Ok(Reply::Created(
                backend,
                session.title,
                slug,
                title,
                dismiss,
                Some(ticket),
                fence.map(|fence| (fence, stamp)),
            )),
            Err(_) => Ok(Reply::CreatedUnbound(session, title)),
        }
    });
}
pub fn choose(s: &mut State, id: String, tx: &mut Tx) {
    s.notifications.supersede_navigation();
    choose_destination(s, id, None, tx);
}

/// Opens a conversation an earlier action produced, unless another navigation began after
/// `ticket` was read. It does not supersede navigation itself, so a click landing meanwhile
/// still proceeds after it.
pub(crate) fn choose_after(s: &mut State, id: String, ticket: u64, tx: &mut Tx) {
    if ticket != s.notifications.navigation_ticket()
        || s.screen
            .launcher()
            .is_some_and(|l| l.cold_selection.is_some())
        || crate::timeline::search::destination_pending(s)
    {
        return;
    }
    choose_destination(s, id, None, tx);
}

pub fn reload_session(s: &mut State, id: String, tx: &mut Tx) {
    s.notifications.supersede_navigation();
    crate::shell::blank_cleanup::abort_for_session(s, &id);
    if !s.screen.is_launcher() && crate::workspace::active_session(s) == Some(id.as_str()) {
        choose_from(s, vec![(id, None)], s.shell.floating_sessions(), None);
    } else {
        choose_destination(s, id, None, tx);
    }
}

fn finish_session_switch(s: &State, tx: &mut Tx) {
    tx.instant();
    if let Some((warm, _)) = pending_warm_preview(s) {
        let bookmark = warm.bookmark.clone();
        crate::chat::reading::Reading::restore(&bookmark, tx);
    }
}

pub(crate) fn choose_child_ticket(s: &mut State, id: String, ticket: Option<u64>, tx: &mut Tx) {
    if !s.screen.is_launcher()
        && crate::workspace::active_session(s) == Some(id.as_str())
        && s.phase != Phase::Failed
    {
        if s.shell.floating_sessions().is_some() {
            s.shell.close_floating(tx);
        }
    } else {
        choose_from_inner(
            s,
            vec![(id, None)],
            s.shell.floating_sessions(),
            ticket,
            false,
            None,
        );
        finish_session_switch(s, tx);
    }
}

pub(crate) fn choose_mission_conversation(
    s: &mut State,
    id: String,
    mission_epoch: Option<(u64, u64)>,
    question: Option<RequestIdentity>,
    tx: &mut Tx,
) {
    s.notifications.supersede_navigation();
    let ticket = s.notifications.navigation_ticket();
    if !s.screen.is_launcher()
        && crate::workspace::active_session(s) == Some(id.as_str())
        && s.phase != Phase::Failed
    {
        if s.shell.floating_panel().is_some() {
            s.shell.close_floating(tx);
        }
        reveal_mission_question(s, question);
    } else {
        choose_from_inner(
            s,
            vec![(id.clone(), None)],
            s.shell.floating_panel(),
            Some(ticket),
            true,
            mission_epoch.map(|epoch| MissionNavigation {
                epoch,
                session_id: id,
                question,
            }),
        );
        finish_session_switch(s, tx);
    }
}

pub(super) fn retry_mission_conversation(
    s: &mut State,
    id: String,
    ticket: Option<u64>,
    mission_navigation: Option<MissionNavigation>,
) {
    choose_from_inner(s, vec![(id, None)], None, ticket, true, mission_navigation);
}

pub(super) fn reveal_mission_question(s: &mut State, question: Option<RequestIdentity>) {
    if let Some(question) = question
        && crate::workspace::active_session(s) == Some(question.session_id.as_str())
    {
        if let Some(agent) = &mut s.agent {
            agent.reveal_mission_question(question);
        } else if let Some(client) = &s.conversation_client_id {
            s.pending_mission_question = Some(Box::new((
                client.clone(),
                s.notifications.navigation_ticket(),
                question,
            )));
        }
    }
}

pub(crate) fn choose_destination(s: &mut State, id: String, ticket: Option<u64>, tx: &mut Tx) {
    crate::shell::blank_cleanup::abort_for_session(s, &id);
    if !s.screen.is_launcher()
        && crate::workspace::active_session(s) == Some(id.as_str())
        && s.phase != Phase::Failed
    {
        if let Some(l) = s.screen.launcher_mut()
            && l.cold_selection.take().is_some()
        {
            l.pending = false;
            l.result = None;
            l.selection_ticket = None;
            l.mission_navigation = None;
            l.close_mission_reader_on_bind = false;
            tx.instant();
        }
        if s.shell.floating_sessions().is_some() {
            s.shell.close_floating(tx);
        }
    } else {
        choose_from(s, vec![(id, None)], s.shell.floating_sessions(), ticket);
        finish_session_switch(s, tx);
    }
}
fn choose_from(
    s: &mut State,
    candidates: Vec<(String, Option<usize>)>,
    dismiss: Option<u64>,
    ticket: Option<u64>,
) {
    choose_from_inner(s, candidates, dismiss, ticket, false, None);
}
fn choose_from_inner(
    s: &mut State,
    mut candidates: Vec<(String, Option<usize>)>,
    dismiss: Option<u64>,
    ticket: Option<u64>,
    close_mission_reader: bool,
    mission_navigation: Option<MissionNavigation>,
) {
    let recovery = candidates
        .first()
        .is_some_and(|(id, step)| step.is_none() && can_rebind(s, id));
    if candidates.is_empty()
        || !crate::workspace::input_ready(s)
        || !recovery && !can_change_session(s)
    {
        return;
    }
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    if !l.can_select_session() {
        return;
    }
    candidates.retain(|(id, _)| !crate::shell::blank_cleanup::is_deleting_session(s, &p.id, id));
    if candidates.is_empty() {
        return;
    }
    let known = s
        .screen
        .launcher()
        .and_then(|l| {
            let (id, visit) = candidates.first()?;
            (candidates.len() == 1
                && visit.is_none()
                && !recovery
                && crate::workspace::active_session(s) != Some(id.as_str())
                && !b.client.has_unattested_stream_drop()
                && !b.client.server_identity_mismatch()
                && b.client.supports("history-prefetch"))
            .then(|| {
                l.sessions
                    .iter()
                    .chain(&l.linked.rows)
                    .find(|row| &row.id == id)
            })
            .flatten()
            .cloned()
        })
        .and_then(|row| Some((b.history_selection_candidate(&p, &row.id)?, row)));
    for (id, _) in &candidates {
        crate::shell::blank_cleanup::abort_for_session(s, id);
    }
    crate::timeline::search::cancel_destination(s);
    // Both cold startup paths wait for the displaced Status request to release its read.
    if known.is_some() {
        s.status_services.hide_goal();
    }
    let goal_drain = known.is_some().then(|| s.goal_read_drain.clone());
    let prefetch_done = known.is_some().then(|| {
        let (done, completion) = bounded(1);
        s.goal_read_drain.track_prefetch(completion);
        done
    });
    if candidates
        .first()
        .is_some_and(|(id, _)| crate::workspace::active_session(s) != Some(id.as_str()))
    {
        s.composer.voice.cancel_dictation();
        crate::chat::session_cache::remember(s);
        if let Some(reader) = &mut s.reader {
            reader.suspend_initial_for_selection();
        }
        crate::timeline::suspend_for_selection(s);
    }
    let may_restore_warm = s
        .workspace
        .as_ref()
        .is_none_or(|ui| ui.transcript_cache_readable());
    let filter_header = crate::settings::window_filter_header(s);
    b.set_window_filter(filter_header.clone());
    let warm_preview = known
        .as_ref()
        .filter(|_| may_restore_warm)
        .and_then(|(candidate, row)| {
            candidate.set_window_filter(filter_header.clone());
            let server = b.client.server_identity()?;
            s.session_snapshots
                .peek_warm_session(candidate, server, &p.path, &row.id)
        });
    let ticket = ticket.or_else(|| known.as_ref().map(|_| s.notifications.navigation_ticket()));
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.cold_selection.take().is_some() {
        l.result = None;
        l.pending = false;
    }
    l.selection_ticket = ticket;
    l.close_mission_reader_on_bind = close_mission_reader;
    l.mission_navigation = mission_navigation;
    if l.adopt_recovered_for
        .as_ref()
        .is_some_and(|(id, expected_ticket)| {
            !(candidates.len() == 1 && candidates[0].0 == *id && *expected_ticket == ticket)
        })
    {
        l.adopt_recovered_for = None;
    }
    l.rebinding_failed = recovery;
    let stamp = known.map(|(candidate, row)| {
        let fence = candidate.history_fence();
        let (stamp_out, stamp) = bounded(1);
        let wake = l.wake.clone();
        let is_warm = warm_preview.is_some();
        let (window, fast_tail) = if candidate.client.supports("history-prefetch") {
            let window_fence = fence.prefetched_window_fence();
            let (window_out, reader) = bounded(1);
            let (display_out, display) = bounded(1);
            let current = window_fence.clone();
            let goal_drain_window = goal_drain.clone();
            let window_candidate = candidate.clone();
            let window_wake = wake.clone();
            crate::platform::spawn(async move {
                if let Some(drain) = goal_drain_window {
                    drain.wait().await;
                }
                if let Some(Some(outcome)) = codenomad_client::runtime::until_closed(
                    &window_out,
                    window_candidate.prefetch_window_for(&current),
                )
                .await
                {
                    if let codenomad_client::backend::PrefetchedWindowOutcome::Page(page) = &outcome
                    {
                        let _ = display_out.try_send((page.stamp.clone(), page.page.clone()));
                    }
                    let _ = window_out.try_send(outcome);
                }
                drop(prefetch_done);
                window_wake();
            });
            let fast_tail = (!is_warm).then(|| {
                let (tail_out, tail_in) = bounded(1);
                let tail_fence = window_fence.clone();
                let tail_candidate = candidate.clone();
                let tail_goal_drain = goal_drain.clone();
                let tail_wake = wake.clone();
                crate::platform::spawn(async move {
                    if let Some(drain) = tail_goal_drain {
                        drain.wait().await;
                    }
                    if let Some(Some(tail)) = codenomad_client::runtime::until_closed(
                        &tail_out,
                        tail_candidate.prefetch_fast_tail(&tail_fence),
                    )
                    .await
                    {
                        let _ = tail_out.try_send(tail);
                    }
                    tail_wake();
                });
                FastTailPrefetch {
                    response: tail_in,
                    fence: window_fence.clone(),
                }
            });
            (
                Some(WindowPrefetch {
                    display,
                    reader,
                    fence: window_fence,
                }),
                fast_tail,
            )
        } else {
            (None, None)
        };
        l.cold_selection = Some(ColdSelection {
            id: row.id,
            title: row.title,
            stamp,
            window,
            fast_tail,
            warm: warm_preview,
            candidate,
            fence,
            retried: false,
        });
        (l.wake)();
        stamp_out
    });
    l.launch_job("sessionList.reload.error", true, async move {
        if let Some(drain) = goal_drain {
            drain.wait().await;
        }
        let mut missing = Vec::new();
        for (id, step) in candidates {
            let started = Instant::now();
            match b.bind_history_selection_with_revert(&p, &id, false).await {
                Ok((bound, session, slug, proof, revert_boundary)) => {
                    if let Some(stamp) = &stamp {
                        let _ = stamp.try_send((proof, revert_boundary));
                    }
                    return Ok(Reply::Selected(
                        missing,
                        Some((bound, session.title, step, started, slug)),
                        dismiss,
                    ));
                }
                Err(err) if err.is::<SessionMissing>() => missing.push((
                    id,
                    err.downcast_ref::<SessionMissing>()
                        .is_some_and(|reason| reason.is_deleted()),
                )),
                Err(err) if missing.is_empty() => return Err(err),
                Err(_) => break,
            }
        }
        Ok(Reply::Selected(missing, None, dismiss))
    });
    if recovery {
        s.commands = None;
        s.incoming = None;
        s.phase = Phase::Reconnecting;
    }
    if s.screen
        .launcher()
        .is_some_and(|l| l.cold_selection.is_some())
    {
        crate::git::defer_panel_reads(s);
        s.renew_scope();
    }
}
fn session_switch_allowed(s: &State) -> bool {
    crate::workspace::input_ready(s) && !crate::workspace::unconfirmed_drafts_full(s)
}

pub fn can_change_session(s: &State) -> bool {
    session_switch_allowed(s)
}

pub fn can_open_child_session(s: &State) -> bool {
    s.screen.launcher().is_some() && session_switch_allowed(s)
}

pub(crate) fn can_rebind_session(s: &State, id: &str) -> bool {
    can_rebind(s, id)
}

pub(super) fn can_rebind(s: &State, id: &str) -> bool {
    !s.screen.is_launcher()
        && s.phase == Phase::Failed
        && !s.composer.pending()
        && !s.status_permissions.writing()
        && crate::workspace::active_session(s) == Some(id)
}
pub fn can_visit(s: &State, back: bool) -> bool {
    s.screen
        .launcher()
        .is_some_and(|l| l.visits.steps(back, shown(s)).next().is_some())
}
pub fn visit(s: &mut State, back: bool) {
    let Some(l) = s.screen.launcher() else { return };
    let candidates = l
        .visits
        .steps(back, shown(s))
        .map(|(step, id)| (id.into(), Some(step)))
        .collect();
    s.notifications.supersede_navigation();
    choose_from(s, candidates, None, None);
}
fn shown(s: &State) -> Option<&str> {
    (!s.screen.is_launcher())
        .then(|| crate::workspace::active_session(s))
        .flatten()
}

pub(super) fn dismiss_origin_panel(s: &mut State, origin: Option<u64>, tx: &mut Tx) {
    if origin.is_some() && origin == s.shell.floating_panel() {
        s.shell.close_floating(tx);
    }
}

fn clear_conversation_only(s: &mut State, forget_display: bool) {
    s.attachments.cancel();
    s.composer.picker.reset();
    s.composer.device.cancel();
    s.commands = None;
    s.incoming = None;
    s.reader = None;
    s.agent = None;
    s.attachments = Default::default();
    s.composer = Default::default();
    s.transcript_display.clear_session(forget_display);
    s.status_permissions.attach(None);
    s.status_services.attach(None);
    s.status_usage.invalidate();
    s.history_detached = false;
    s.stream_offline = false;
    s.loading_from_connected_workspace = false;
    s.messages.clear();
    s.chat_title.clear();
    s.draft = TextEdit::new("");
    s.phase = Phase::Ready;
}

pub(crate) fn can_close_session(s: &State) -> bool {
    let tab_key = s.workspace.as_ref().map(|ui| ui.active_key()).or_else(|| {
        s.screen
            .launcher()
            .and_then(|l| l.project.as_ref())
            .map(|p| p.id.as_str())
    });
    !s.screen.is_launcher()
        && can_change_session(s)
        && !s.composer.device.busy()
        && !tab_key.is_some_and(|key| s.documents.has_tab_edits(key))
        && !s
            .files
            .as_ref()
            .is_some_and(|ui| ui.document.pending() || ui.document.dirty())
        && s.screen
            .launcher()
            .is_some_and(|l| l.project.is_some() && !l.pending)
        && if s.workspace.is_some() {
            crate::workspace::active_session(s).is_some()
        } else {
            s.phase != Phase::Streaming
                && s.draft.text.is_empty()
                && s.composer.draft.attachments.is_empty()
                && s.composer.unconfirmed_id().is_none()
                && !s.command_receipts.has_for_state(s)
        }
}

pub fn close_session(s: &mut State, tx: &mut Tx) -> bool {
    if !can_close_session(s) {
        return false;
    }
    if let Some(id) = crate::workspace::active_session(s).map(str::to_owned) {
        crate::workspace::unselect_session(s, &id);
    }
    if let Some(agent) = s.agent.as_ref()
        && let Some((out_base, out_ws, out_ses)) = s.transcript_display.scope()
    {
        s.saved_form_drafts.save(out_base, out_ws, out_ses, agent);
    }
    s.notifications.supersede_navigation();
    crate::timeline::search::close(s);
    clear_conversation_only(s, false);
    s.show_launcher();
    if let Some(files) = &mut s.files {
        files.close_reader();
        files.online(false);
    }
    if s.git.owner.is_some() {
        crate::git::online(s, false);
    }
    crate::git::detach_session(s);
    crate::workspace::schedule_catalogue_refresh(s);
    tx.instant();
    true
}

pub(super) fn retire_session(s: &mut State, id: &str, recover_draft: bool) {
    let unselected = if recover_draft {
        crate::workspace::unselect_missing(s, id)
    } else {
        crate::workspace::unselect_session(s, id)
    };
    if !unselected {
        return;
    }
    if let Some(project_id) = s
        .screen
        .launcher()
        .and_then(|l| l.project.as_ref())
        .map(|p| p.id.clone())
    {
        s.session_snapshots.remove_session(&project_id, id);
        s.saved_form_drafts.remove_session(&project_id, id);
    }
    clear_pending_warm_preview(s, Some(id));
    clear_conversation_only(s, true);
    s.files = None;
    s.show_launcher();
    if let Some(l) = s.screen.launcher_mut() {
        l.sessions.retain(|row| row.id != id);
        l.bump_sessions_revision();
        l.error = Some("rune.open_error");
    }
}
pub(crate) fn bind(
    s: &mut State,
    b: Backend,
    title: String,
    visit: Option<usize>,
    slug: &str,
    tx: &mut Tx,
) {
    bind_selected(s, b, title, visit, slug, None, tx);
}

pub(super) fn bind_selected(
    s: &mut State,
    b: Backend,
    title: String,
    visit: Option<usize>,
    slug: &str,
    cold: Option<ColdHistory>,
    tx: &mut Tx,
) {
    bind_at(s, b, title, visit, slug, None, false, cold, tx);
}

pub(super) fn bind_created(
    s: &mut State,
    b: Backend,
    title: String,
    slug: &str,
    proof: PlacementProof,
    tx: &mut Tx,
) {
    if let Some(l) = s.screen.launcher_mut() {
        l.search_results.invalidate();
    }
    bind_at(
        s,
        b,
        title,
        None,
        slug,
        None,
        true,
        cold_from_proof(proof),
        tx,
    );
}

pub(crate) fn bind_restored(
    s: &mut State,
    b: Backend,
    title: String,
    slug: &str,
    proof: PlacementProof,
    tx: &mut Tx,
) {
    bind_at(
        s,
        b,
        title,
        None,
        slug,
        None,
        false,
        cold_from_proof(proof),
        tx,
    );
}

pub(crate) fn bind_search(
    s: &mut State,
    b: Backend,
    title: String,
    slug: &str,
    message: String,
    tx: &mut Tx,
) {
    bind_at(s, b, title, None, slug, Some(message), false, None, tx);
}

#[allow(clippy::too_many_arguments)]
fn bind_at(
    s: &mut State,
    b: Backend,
    title: String,
    visit: Option<usize>,
    slug: &str,
    anchor: Option<String>,
    adopt_recovered: bool,
    mut cold: Option<ColdHistory>,
    tx: &mut Tx,
) {
    let same_session =
        !s.screen.is_launcher() && crate::workspace::active_session(s) == Some(b.session.as_str());
    let changed_placement = same_session
        && s.transcript_display
            .messages
            .backend()
            .is_some_and(|old| old.session_directory != b.session_directory);
    let same_workspace = s
        .transcript_display
        .scope()
        .is_some_and(|(base, ws, _)| base == b.base && ws == b.workspace);
    let was_connected_workspace = !same_session
        && same_workspace
        && !s.screen.is_launcher()
        && !s.stream_offline
        && (matches!(s.phase, Phase::Ready | Phase::Streaming)
            || (s.phase == Phase::Loading && s.loading_from_connected_workspace));
    let same_checkout = was_connected_workspace
        && s.transcript_display
            .messages
            .backend()
            .is_some_and(|old| old.same_checkout(&b));
    let should_adopt = adopt_recovered
        || s.screen
            .launcher_mut()
            .and_then(|l| l.adopt_recovered_for.take())
            .is_some_and(|(id, expected_ticket)| {
                id == b.session
                    && expected_ticket
                        .is_none_or(|ticket| ticket == s.notifications.navigation_ticket())
            });
    if let Some(l) = s.screen.launcher_mut() {
        l.visits
            .record(&b.session, visit, l.listed_sessions.contains(&b.session));
        let mut sessions_changed = false;
        if let Some(row) = l.sessions.iter_mut().find(|row| row.id == b.session) {
            if row.title != title {
                row.title.clone_from(&title);
                sessions_changed = true;
            }
        } else if let Some(row) = l.linked.rows.iter_mut().find(|row| row.id == b.session) {
            if row.title != title {
                row.title.clone_from(&title);
                sessions_changed = true;
            }
        } else {
            insert_opened_by_activity(
                &mut l.sessions,
                Session {
                    id: b.session.clone(),
                    title: title.clone(),
                },
                l.connection.as_ref(),
                l.project.as_ref(),
            );
            sessions_changed = true;
        }
        if sessions_changed {
            l.bump_sessions_revision();
        }
    }
    if !same_session
        && !s.screen.is_launcher()
        && let Some(agent) = s.agent.as_ref()
        && let Some((out_base, out_ws, out_ses)) = s.transcript_display.scope()
    {
        s.saved_form_drafts.save(out_base, out_ws, out_ses, agent);
    }
    let picker = same_checkout.then(|| std::mem::take(&mut s.composer.picker));
    if !same_session {
        crate::chat::session_cache::remember(s);
    }
    let draft = crate::workspace::bound_with_adopt(s, &b, should_adopt);
    if let Some(picker) = picker {
        s.composer.picker.reuse_checkout(picker, &b);
    }
    let timeline_rebind = crate::timeline::rebind_state(s);
    s.transcript_display.bind(&b.base, &b.workspace, &b.session);
    s.transcript_display.messages.seed_backend(b.clone());
    crate::timeline::restore_rebind_state(s, timeline_rebind);
    s.chat_title = title;
    // Seed the new reader's reading position only within the same conversation occurrence.
    if !same_session || !same_workspace {
        s.reader = None;
    }
    if !same_session || changed_placement {
        if same_checkout {
            if let Some(files) = &mut s.files {
                files.switch_session(&b);
            }
            if let Some(agent) = &mut s.agent {
                agent.switch_session(b.clone(), s.wake.clone());
                if let Some((drafts, reasons)) =
                    s.saved_form_drafts.take(&b.base, &b.workspace, &b.session)
                {
                    agent.restore_saved_drafts(drafts, reasons);
                }
            }
        } else {
            crate::files::bind(s, &b);
            s.agent = None;
        }
        s.attachments = Default::default();
        s.messages.clear();
        s.can_older = false;
    } else if let Some(agent) = &mut s.agent {
        if !agent.uses_connection(&b) {
            agent.reauthenticate(crate::agent::start(b.clone(), s.wake.clone()));
            crate::files::bind(s, &b);
        } else {
            // This is the same owned occurrence and session; the in-flight reply guard stays live.
            agent.mark_offline();
            if matches!(s.phase, Phase::Failed | Phase::Reconnecting) {
                crate::git::close_preview(s);
                if let Some(files) = &mut s.files {
                    files.close_reader();
                }
            }
        }
    } else if s.files.as_ref().is_none_or(|ui| !ui.uses_connection(&b)) {
        crate::files::bind(s, &b);
    } else if matches!(s.phase, Phase::Failed | Phase::Reconnecting) {
        crate::git::close_preview(s);
        if let Some(files) = &mut s.files {
            files.close_reader();
        }
    }
    s.draft = TextEdit::new(draft);
    crate::composer::literal::restore(&mut s.draft, &s.composer.draft.literal_spans);
    if !(same_session && s.phase == Phase::Reconnecting) {
        s.phase = Phase::Loading;
    }
    s.loading_from_connected_workspace = was_connected_workspace;
    if !same_checkout {
        crate::git::online(s, false);
    }
    crate::git::connected_placed(s, &b, slug);
    crate::workspace::restore_files_mode(s);
    s.paging = false;
    s.history_error = false;
    s.history_detached = false;
    s.revision += 1;
    let fence = cold
        .as_ref()
        .filter(|cold| cold.selection)
        .map(|cold| cold.fence.clone());
    let initial_window = cold.as_ref().and_then(|cold| {
        let window = cold.window.as_ref()?;
        Some(codenomad_client::recovery::InitialWindow {
            stamp: cold.stamp.clone()?,
            response: window.reader.clone(),
            fence: window.fence.clone(),
        })
    });
    let cache_scope = cold.as_ref().and_then(|cold| {
        let project = s.screen.launcher()?.project.as_ref()?;
        crate::chat::session_cache::Scope::new(&b, &project.path, cold.stamp.as_deref()?)
    });
    let filter_header = crate::settings::window_filter_header(s);
    b.set_window_filter(filter_header.clone());
    let bound_for_tail = b.clone();
    crate::transport::start_bound_at(s, b, anchor, same_checkout, fence, initial_window);
    let may_restore = s
        .workspace
        .as_ref()
        .is_none_or(|ui| ui.transcript_cache_readable());
    let mut restored_bookmark: Option<crate::chat::reading::Bookmark> = None;
    let cached_snapshot = if may_restore
        && cold.is_some()
        && let Some(scope) = &cache_scope
    {
        s.session_snapshots
            .get_for_filter(scope, filter_header.as_deref())
    } else {
        None
    };
    let disk_skip = cached_snapshot.as_ref().map_or(0, |snapshot| {
        if snapshot.hydrated {
            0
        } else {
            crate::chat::transcript::tail_start_for_visible_rows(
                s,
                &snapshot.messages,
                crate::chat::reader::FIRST_DRAW_ROWS,
            )
        }
    });
    if let Some(reader) = &mut s.reader
        && let Some(cold) = &mut cold
    {
        if cold.selection {
            reader.prioritize_first_draw();
        }
        if let Some(snapshot) = cached_snapshot {
            if snapshot.hydrated && snapshot.messages.is_empty() && !snapshot.can_older {
                if reader.mark_cached_empty_preview(cold.fence.clone()) {
                    s.messages.clear();
                    s.can_older = false;
                    reader.cached_context_avail = snapshot.avail_tokens;
                }
            } else if !snapshot.messages.is_empty()
                && if snapshot.hydrated {
                    reader.mark_cached_preview(cold.fence.clone())
                } else {
                    reader.mark_unhydrated_cached_preview(cold.fence.clone())
                }
            {
                let hydrated = snapshot.hydrated;
                let bookmark = snapshot.bookmark;
                let skip = disk_skip;
                s.messages = snapshot.messages.into_iter().skip(skip).collect();
                s.can_older = snapshot.can_older || skip > 0;
                reader.cached_context_avail = snapshot.avail_tokens;
                if hydrated
                    && let crate::chat::reading::Bookmark::Message { ref id, .. } = bookmark
                    && s.messages.iter().any(|row| row.id == *id)
                {
                    restored_bookmark = Some(bookmark);
                }
            }
        }
        reader.snapshot_scope = cache_scope.map(|scope| Box::new((scope, cold.fence.clone())));
    }
    if let Some(cold) = cold {
        let mut reader = s.reader.take();
        if let Some(reader_mut) = reader.as_mut() {
            if let (Some(stamp), Some(window)) = (cold.stamp, cold.window) {
                reader_mut.prefetch(stamp, window.display, window.fence);
            }
            let upgrading_unhydrated = reader_mut.has_unhydrated_preview();
            if (s.messages.is_empty() || upgrading_unhydrated)
                && !reader_mut.has_empty_preview()
                && let Some(fast_tail) = cold.fast_tail
            {
                reader_mut.prefetch_fast_tail(
                    fast_tail.response,
                    fast_tail.fence,
                    cold.revert_boundary,
                );
                if let Some((rows, has_older)) =
                    reader_mut.take_fast_tail(&bound_for_tail, |rows| {
                        rows.iter()
                            .any(|row| crate::chat::transcript::row_has_visible_content(s, row))
                    })
                {
                    s.messages = rows;
                    s.can_older = has_older;
                    s.transcript_display
                        .reading_mut()
                        .note_content_layout_change();
                }
            }
            let upgrading_preview =
                reader_mut.has_fast_tail_preview() || reader_mut.has_unhydrated_preview();
            if (s.messages.is_empty() || upgrading_preview)
                && !reader_mut.has_empty_preview()
                && let Some(page) = reader_mut.take_prefetched()
            {
                let (rows, can_older) = if upgrading_preview {
                    (page.rows, page.older.is_some())
                } else {
                    let first_rows = crate::chat::reader::FIRST_DRAW_ROWS;
                    let mut rows = page.rows;
                    if reader_mut.awaiting_first_draw().is_some() && rows.len() > first_rows {
                        let start = crate::chat::transcript::tail_start_for_visible_rows(
                            s, &rows, first_rows,
                        );
                        if start > 0 {
                            rows = rows.split_off(start);
                            (rows, true)
                        } else {
                            (rows, page.older.is_some())
                        }
                    } else {
                        (rows, page.older.is_some())
                    }
                };
                s.messages = rows;
                s.can_older = can_older;
                s.transcript_display.note_session_candidates_changed();
                s.transcript_display
                    .reading_mut()
                    .note_content_layout_change();
            }
        }
        s.reader = reader;
    }
    if let Some(bookmark) = &restored_bookmark {
        if let Some(reader) = &mut s.reader {
            reader.anchor_in_place(bookmark.clone());
        }
        s.transcript_display
            .reading_mut()
            .apply_restored(bookmark, s.revision, false);
    }
    s.show_chat();
    crate::workspace::capture(s);
    if !same_session {
        tx.instant();
        if let Some(bookmark) = &restored_bookmark {
            crate::chat::reading::Reading::restore(bookmark, tx);
        } else {
            tx.scroll_to_bottom_instant("history");
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn attach(s: &mut State, b: Backend) {
    crate::transport::start_bound(s, b);
}
#[cfg(feature = "test-support")]
pub fn back(s: &mut State) {
    if !matches!(s.phase, Phase::Ready | Phase::Failed)
        || (!s.draft.text.is_empty() && s.workspace.is_none())
        || crate::agent::navigation_blocked(s)
        || s.screen.launcher().is_none()
    {
        return;
    }
    crate::workspace::capture(s);
    s.agent = None;
    s.commands = None;
    s.incoming = None;
    s.reader = None;
    s.files = None;
    if let Some(git) = &mut s.git.owner {
        git.online(false);
        git.close_preview();
    }
    s.show_launcher();
    list(s, false);
}

#[cfg(test)]
mod session_switch_tests {
    use super::*;
    use crate::agent_api::{Form, FormOwner};
    use rune::{Env, Runtime};
    use serde_json::json;

    fn test_backend(workspace: &str, session: &str) -> Backend {
        Backend {
            workspace: workspace.into(),
            session: session.into(),
            client_id: format!("client-{session}"),
            ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
        }
    }

    fn sample_question_form(id: &str) -> Form {
        Form {
            tool: None,
            infer_websearch: false,
            owner: FormOwner::Session,
            id: id.into(),
            title: "Questions".into(),
            fields: vec![
                json!({
                    "key": "color",
                    "label": "Couleur",
                    "description": "Quelle couleur ?",
                    "type": "string",
                    "required": false,
                    "custom": true,
                    "options": [
                        {"value": "Bleu", "label": "Bleu"},
                        {"value": "Vert", "label": "Vert"}
                    ]
                }),
                json!({
                    "key": "fruits",
                    "label": "Fruits",
                    "description": "Quels fruits ?",
                    "type": "multiselect",
                    "required": false,
                    "custom": true,
                    "options": [
                        {"value": "Pomme", "label": "Pomme"},
                        {"value": "Poire", "label": "Poire"}
                    ]
                }),
            ],
        }
    }

    fn setup_workspace_state() -> (Runtime<State>, Backend, Backend) {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        crate::workspace::opened(&mut s, &project);
        let b_a = test_backend(&project.id, "ses-a");
        let b_b = test_backend(&project.id, "ses-b");
        if let Some(l) = s.screen.launcher_mut() {
            l.sessions = vec![
                Session {
                    id: "ses-a".into(),
                    title: "Session A".into(),
                },
                Session {
                    id: "ses-b".into(),
                    title: "Session B".into(),
                },
            ];
            l.listed_sessions.insert("ses-a".into());
            l.listed_sessions.insert("ses-b".into());
        }
        let mut rt = Runtime::new(s, crate::view, (1200.0, 800.0), Env::new(true, 1.0));
        rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
        rt.state.phase = Phase::Ready;
        (rt, b_a, b_b)
    }

    #[test]
    fn mission_question_survives_binding_a_conversation_without_a_warm_dock() {
        let (mut rt, _, worker) = setup_workspace_state();
        let (out, incoming) = bounded(1);
        rt.update(|s, tx| {
            bind(s, worker.clone(), "Worker".into(), None, "root", tx);
            assert!(s.agent.is_none());
            reveal_mission_question(
                s,
                Some(RequestIdentity {
                    session_id: worker.session.clone(),
                    id: "exact".into(),
                    form: true,
                }),
            );
            s.incoming = Some(incoming);
            out.try_send(crate::transport::Event::Connected(worker.clone()))
                .unwrap();
            assert!(crate::poll_chat(s, 4));
            let dock = s.agent.as_mut().unwrap();
            dock.test_apply_forms(vec![
                sample_question_form("older"),
                sample_question_form("exact"),
            ]);
            assert_eq!(dock.selected, "exact");
            assert!(!dock.dock_collapsed);
        });
    }

    #[test]
    fn checked_form_does_not_block_switch_and_roundtrip_restores_and_cleans_up_draft() {
        let (mut rt, b_a, b_b) = setup_workspace_state();
        let (handle_a, _jobs_a, _keep_a) = crate::agent::Handle::test_with_jobs();
        let mut agent_a = crate::agent::Ui::new(handle_a);
        agent_a.known = true;
        agent_a.online = true;
        agent_a.mark_pending_known();
        agent_a.test_apply_forms(vec![sample_question_form("form-1")]);
        agent_a
            .drafts
            .get_mut(&("form-1".into(), "color".into()))
            .unwrap()
            .choose_option("Bleu");
        agent_a
            .drafts
            .get_mut(&("form-1".into(), "fruits".into()))
            .unwrap()
            .toggle("Pomme");
        assert!(agent_a.has_unsaved_form_drafts());
        assert!(agent_a.navigation_blocked());
        rt.state.agent = Some(agent_a);

        // A checked form must NOT block session switching or child navigation.
        assert!(can_change_session(&rt.state));
        assert!(can_open_child_session(&rt.state));

        // Switch A -> B saves A's form drafts.
        rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
        assert!(can_visit(&rt.state, true));

        // Switch B -> A and simulate Event::Connected restoring saved drafts before apply_forms.
        rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
        let (handle_a2, _jobs_a2, _keep_a2) = crate::agent::Handle::test_with_jobs();
        let mut agent_a2 = crate::agent::Ui::new(handle_a2);
        if let Some((drafts, reasons)) =
            rt.state
                .saved_form_drafts
                .take(&b_a.base, &b_a.workspace, &b_a.session)
        {
            agent_a2.restore_saved_drafts(drafts, reasons);
        }
        agent_a2.test_apply_forms(vec![sample_question_form("form-1")]);
        assert_eq!(
            agent_a2
                .drafts
                .get(&("form-1".into(), "color".into()))
                .and_then(|d| d.choice.as_deref()),
            Some("Bleu")
        );
        assert!(
            agent_a2
                .drafts
                .get(&("form-1".into(), "fruits".into()))
                .is_some_and(|d| d.selected.contains("Pomme"))
        );

        // Once the form is answered/cancelled (absent from server snapshot), its draft is cleaned.
        agent_a2.test_apply_forms(vec![]);
        assert!(!agent_a2.has_unsaved_form_drafts());
        rt.state.agent = Some(agent_a2);
        rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
        assert!(
            rt.state
                .saved_form_drafts
                .take(&b_a.base, &b_a.workspace, &b_a.session)
                .is_none(),
            "answered/cancelled form must not persist stale drafts"
        );

        // Retiring a session purges its saved form drafts too.
        rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
        let (handle_a3, _jobs_a3, _keep_a3) = crate::agent::Handle::test_with_jobs();
        let mut agent_a3 = crate::agent::Ui::new(handle_a3);
        agent_a3.test_apply_forms(vec![sample_question_form("form-2")]);
        agent_a3
            .drafts
            .get_mut(&("form-2".into(), "color".into()))
            .unwrap()
            .choose_option("Vert");
        rt.state.agent = Some(agent_a3);
        rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
        rt.state
            .saved_form_drafts
            .remove_session(&b_a.workspace, &b_a.session);
        assert!(
            rt.state
                .saved_form_drafts
                .take(&b_a.base, &b_a.workspace, &b_a.session)
                .is_none()
        );
    }

    #[test]
    fn switch_allowed_during_messages_pending_composer_send_and_agent_busy_and_ignores_stale_async()
    {
        let (mut rt, b_a, b_b) = setup_workspace_state();

        // 1. messages.pending() must not block session switch and clears on switch.
        rt.state.transcript_display.messages.test_mark_pending();
        assert!(rt.state.transcript_display.messages.pending());
        assert!(can_change_session(&rt.state));
        assert!(can_open_child_session(&rt.state));
        rt.state.transcript_display.messages = Default::default();

        // 2. composer.blocks_navigation() (in-flight prompt send) must not block session switch.
        if let Some(a) = rt.state.agent.as_mut() {
            a.test_mark_ready();
        }
        let (cmd_tx, cmd_rx) = bounded(2);
        let (old_ev_tx, old_ev_rx) = bounded(4);
        rt.state.commands = Some(cmd_tx);
        rt.state.incoming = Some(old_ev_rx);
        rt.state.draft = TextEdit::new("in-flight prompt");
        rt.update(|s, tx| crate::composer::send(s, tx, false));
        let crate::transport::Command::Prompt(first) = cmd_rx.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let first = first.id.unwrap();
        assert!(rt.state.composer.blocks_navigation());
        assert!(can_change_session(&rt.state));

        // 3. agent::navigation_blocked() (busy model/agent change + stopping) must not block switch.
        let (handle_old, _jobs_old, _keep_old) = crate::agent::Handle::test_with_jobs();
        let mut agent_old = crate::agent::Ui::new(handle_old);
        agent_old.busy = true;
        agent_old.stopping = true;
        assert!(agent_old.navigation_blocked());
        rt.state.agent = Some(agent_old);
        assert!(crate::agent::navigation_blocked(&rt.state));
        assert!(can_change_session(&rt.state));

        // Switch immediately to Session B.
        rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
        assert!(!rt.state.transcript_display.messages.pending());
        assert!(!rt.state.composer.blocks_navigation());
        assert!(rt.state.agent.is_none());

        old_ev_tx
            .try_send(crate::transport::Event::PromptAcknowledged {
                attempted: "unrelated".into(),
                outcome: crate::transport::PromptOutcome::Rejected,
            })
            .unwrap();
        rt.update(|s, tx| {
            crate::workspace::poll(s, 0.0, tx);
        });
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
        assert!(!rt.state.composer.send_error);

        // Returning to Session A restores the departing in-flight prompt text and its unconfirmed
        // anti-replay lock so an unacknowledged send is never silently lost.
        rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
        assert_eq!(rt.state.draft.text, "in-flight prompt");
        assert!(
            rt.state.composer.unconfirmed_id().is_some(),
            "departed in-flight send must retain its unconfirmed anti-replay lock on return"
        );

        old_ev_tx
            .try_send(crate::transport::Event::PromptAcknowledged {
                attempted: first,
                outcome: crate::transport::PromptOutcome::Rejected,
            })
            .unwrap();
        rt.update(|s, tx| {
            crate::workspace::poll(s, 0.0, tx);
        });
        assert!(rt.state.composer.unconfirmed_id().is_none());
        assert_eq!(rt.state.draft.text, "in-flight prompt");
        let (cmd_tx, cmd_rx) = bounded(1);
        let (ev_tx, ev_rx) = bounded(1);
        rt.state.phase = Phase::Ready;
        rt.state.commands = Some(cmd_tx);
        rt.state.incoming = Some(ev_rx);
        rt.state.draft = TextEdit::new("refused before rebind");
        rt.update(|s, tx| crate::composer::send(s, tx, false));
        let crate::transport::Command::Prompt(prompt) = cmd_rx.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        ev_tx
            .try_send(crate::transport::Event::PromptAcknowledged {
                attempted: prompt.id.unwrap(),
                outcome: crate::transport::PromptOutcome::Rejected,
            })
            .unwrap();
        rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
        assert!(!rt.state.composer.send_error);
        rt.update(|s, tx| bind(s, b_a, "Session A".into(), None, "root", tx));
        assert_eq!(rt.state.draft.text, "refused before rebind");
        assert!(rt.state.composer.unconfirmed_id().is_none());
    }

    #[test]
    fn close_and_retire_session_clear_transcript_display_scope_and_transient_state() {
        let (mut rt, b_a, _) = setup_workspace_state();
        rt.state
            .transcript_display
            .bind(&b_a.base, &b_a.workspace, &b_a.session);
        crate::transcript_state::Display::toggle(&mut rt.state, "tool-disclosure");
        rt.state.transcript_display.search_highlight =
            Some(crate::chat::search_hit::SearchHit::new(
                &codenomad_client::search::Hit {
                    session: b_a.session.clone(),
                    message: "msg-1".into(),
                    role: "assistant".into(),
                    part: 0,
                    kind: codenomad_client::search::Kind::Text,
                    excerpt: "needle".into(),
                },
                "needle",
                false,
            ));
        assert_eq!(
            rt.state.transcript_display.scope(),
            Some((
                b_a.base.as_str(),
                b_a.workspace.as_str(),
                b_a.session.as_str()
            ))
        );

        // close_session clears active transcript scope & transient state while preserving saved toggles.
        rt.update(|s, tx| {
            assert!(close_session(s, tx));
        });
        assert!(rt.state.transcript_display.scope().is_none());
        assert!(rt.state.transcript_display.search_highlight.is_none());
        assert!(!rt.state.transcript_display.toggled("tool-disclosure"));

        // Reopening the same session re-enters Display::bind cleanly and restores saved toggles.
        rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
        assert_eq!(
            rt.state.transcript_display.scope(),
            Some((
                b_a.base.as_str(),
                b_a.workspace.as_str(),
                b_a.session.as_str()
            ))
        );
        assert!(rt.state.transcript_display.toggled("tool-disclosure"));
        assert!(rt.state.transcript_display.search_highlight.is_none());

        // retire_session forgets the deleted session's saved disclosure state as well.
        rt.update(|s, _| retire_session(s, &b_a.session, false));
        assert!(rt.state.transcript_display.scope().is_none());
        rt.state
            .transcript_display
            .bind(&b_a.base, &b_a.workspace, &b_a.session);
        assert!(!rt.state.transcript_display.toggled("tool-disclosure"));
    }
}
