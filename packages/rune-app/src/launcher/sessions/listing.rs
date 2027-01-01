//! Session listing, pagination budgets, protected-row merging, and omitted-visit probes.
use super::super::{Backend, Instant, Launcher, Reply, Session, Sessions, State, bounded};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
};

pub(super) const MAX_SESSION_PAGES: usize = 1_000;
pub(super) const MAX_SESSION_TEXT_BYTES: usize = 24 * 1024 * 1024;
const MAX_ANCESTOR_DEPTH: usize = 64;

pub(super) fn cursor_hash(cursor: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    cursor.hash(&mut hash);
    hash.finish()
}

/// Expands protected seed IDs with up to `MAX_ANCESTOR_DEPTH` ancestors per seed,
/// terminating early on cycles or already-protected ancestors.
pub(super) fn collect_protected_ancestors<F>(
    mut protected: HashSet<String>,
    mut parent_of: F,
) -> HashSet<String>
where
    F: FnMut(&str) -> Option<String>,
{
    let seeds: Vec<String> = protected.iter().cloned().collect();
    for seed in seeds {
        let mut cursor = seed;
        for _ in 0..MAX_ANCESTOR_DEPTH {
            let Some(parent) = parent_of(&cursor) else {
                break;
            };
            if !protected.insert(parent.clone()) {
                break;
            }
            cursor = parent;
        }
    }
    protected
}

impl Launcher {
    pub(crate) fn protected_session_ids_for(
        &self,
        active: Option<&str>,
        mut protected: HashSet<String>,
    ) -> HashSet<String> {
        if let Some(active_id) = active {
            protected.insert(active_id.to_owned());
        }
        if let (Some(backend), Some(project)) = (&self.connection, &self.project) {
            protected.retain(|id| {
                active == Some(id.as_str()) || !backend.is_session_archived(project, id)
            });
            protected =
                collect_protected_ancestors(protected, |id| backend.session_parent_id(project, id));
        }
        protected
    }
}

/// Collect session IDs that must survive non-deletion refreshes: the active session,
/// every favorite session, and every observed ancestor of those sessions.
pub(in crate::launcher) fn protected_session_ids(s: &State) -> HashSet<String> {
    let active = crate::workspace::active_session(s).map(str::to_owned);
    let mut protected = s.session_actions.favorite_ids();
    if let Some(l) = s.screen.launcher() {
        return l.protected_session_ids_for(active.as_deref(), protected);
    }
    if let Some(active_id) = active {
        protected.insert(active_id);
    }
    protected
}

/// Pure O(N + K log K) merge of preserved protected rows into `rows` using a family-activity map
/// (descending timestamp, tie-broken by ID descending), keeping unknown-activity rows at the tail.
pub(super) fn merge_protected_rows_with_activity(
    rows: &mut Vec<Session>,
    protected_rows: Vec<Session>,
    activity: &HashMap<String, u64>,
) {
    if protected_rows.is_empty() {
        return;
    }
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

/// Merge preserved protected rows (favorites / active session) into `rows` in O(N + K log K)
/// using a single family-activity snapshot (unarchived descendant `latestUpdated`), avoiding
/// quadratic per-row locking and staying consistent with `catalogue::families::project`.
pub(super) fn merge_protected_by_activity(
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
    merge_protected_rows_with_activity(rows, protected_rows, &activity);
}

/// Pure activity-ordered insertion for a newly opened session absent from the current listing.
pub(super) fn insert_opened_row_with_activity(
    rows: &mut Vec<Session>,
    row: Session,
    activity: &HashMap<String, u64>,
) {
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

pub(super) fn insert_opened_by_activity(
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
    insert_opened_row_with_activity(rows, row, &activity);
}

/// Pure pagination-budget decision guarding total text bytes, page count, and cursor cycles.
pub(super) fn can_page_more(
    sessions: &[Session],
    next: Option<&str>,
    consumed_cursors: &HashSet<u64>,
) -> bool {
    let bytes: usize = sessions
        .iter()
        .map(|row| row.id.len() + row.title.len())
        .sum();
    bytes < MAX_SESSION_TEXT_BYTES
        && next.is_some_and(|next| {
            consumed_cursors.len() + 1 < MAX_SESSION_PAGES
                && !consumed_cursors.contains(&cursor_hash(next))
        })
}

/// Pure decision controlling whether a passive listing replaces the root pagination cursor.
pub(super) fn should_reset_listing_cursor(
    authoritative: bool,
    includes_linked: bool,
    reset_cursor: bool,
    had_next: bool,
    page_has_next: bool,
    complete: bool,
) -> bool {
    let root_page = authoritative || !includes_linked;
    root_page && (reset_cursor || !had_next && page_has_next || complete)
}

impl Launcher {
    /// The creation event and the reply to a local click can arrive in either order.
    pub(crate) fn insert_created(&mut self, row: Session) {
        if self
            .sessions
            .iter()
            .chain(&self.linked.rows)
            .any(|s| s.id == row.id)
        {
            return;
        }
        insert_opened_by_activity(
            &mut self.sessions,
            row,
            self.connection.as_ref(),
            self.project.as_ref(),
        );
        self.finish_listing();
    }

    #[cfg(test)]
    pub(in crate::launcher) fn apply_directory_refresh(
        &mut self,
        page: Sessions,
        selected: Option<&str>,
    ) {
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

    pub(in crate::launcher) fn consume_cursor(&mut self, cursor: &str) {
        self.consumed_cursors.insert(cursor_hash(cursor));
    }

    pub(crate) fn can_page(&self) -> bool {
        can_page_more(&self.sessions, self.next.as_deref(), &self.consumed_cursors)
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
        self.visits.observe_listing(&listed);
        if should_reset_listing_cursor(
            authoritative,
            includes_linked,
            reset_cursor,
            self.next.is_some(),
            page.next.is_some(),
            complete,
        ) {
            self.listed_sessions = listed;
            self.next = page.next;
            self.consumed_cursors.clear();
            self.listing_epoch = self.listing_epoch.wrapping_add(1);
        }
        if complete && includes_linked {
            self.linked.replace_with_authoritative();
        }
        self.finish_listing();
        if complete {
            self.check_omitted_visits();
        }
    }

    pub(in crate::launcher) fn apply_listing(
        &mut self,
        page: Sessions,
        more: bool,
        selected: Option<&str>,
    ) {
        self.apply_listing_preserving(page, more, selected, &HashSet::new());
    }

    pub(in crate::launcher) fn apply_listing_preserving(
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
        self.finish_listing();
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

    pub(in crate::launcher) fn listed_visits_not_seen(&self) -> Vec<String> {
        self.visits
            .listed_ids()
            .filter(|id| !self.listed_sessions.contains(*id))
            .map(str::to_owned)
            .collect()
    }

    pub(in crate::launcher) fn check_omitted_visits(&mut self) {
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
        super::super::retry_detached_reconcile(s);
    }
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    if !more && l.projects_stale {
        super::super::connection::start_projects_refresh(l);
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
