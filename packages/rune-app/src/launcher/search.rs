use super::Launcher;
use crate::{
    State,
    backend::Backend,
    catalog::Session,
    history::Result,
    platform::{self, reads},
};
use codenomad_client::{
    Receiver, Sender, bounded,
    catalog::{FilterCursor, FilterPage},
    http::SessionArchiveRead,
};
use std::{collections::HashSet, time::Duration};

/// Reads a search chains by itself before it asks for "More".
pub(crate) const AUTO_READS: u8 = 32;

type SearchFlight = (
    Sender<()>,
    Receiver<Result<FilterPage>>,
    SessionArchiveRead,
    bool,
);

#[derive(Default)]
pub(crate) struct Search {
    scope: Option<Scope>,
    result: Option<SearchFlight>,
    pub rows: Vec<Session>,
    children: HashSet<String>,
    ready: bool,
    failed: bool,
    refresh: bool,
    next: Option<FilterCursor>,
    advance: bool,
    /// Reads since the search started or "More" was asked.
    reads: u8,
    /// What the running search has returned: the rows to keep once it is complete.
    returned: HashSet<String>,
    /// Set while rows found under another worktree or archive filter are still kept.
    carried: bool,
    title_pass: bool,
    title_pass_complete: bool,
}
struct Scope {
    backend: Backend,
    project_id: String,
    query: String,
    directory: Option<String>,
    stream: u64,
    archived: Option<bool>,
}

struct Demand<'a> {
    backend: &'a Backend,
    project_id: &'a str,
    query: &'a str,
    directory: Option<&'a str>,
    stream: u64,
    archived: Option<bool>,
}

impl Scope {
    fn capture(demand: Demand<'_>) -> Self {
        Self {
            backend: demand.backend.clone(),
            project_id: demand.project_id.to_owned(),
            query: demand.query.to_owned(),
            directory: demand.directory.map(str::to_owned),
            stream: demand.stream,
            archived: demand.archived,
        }
    }

    fn same_query(&self, demand: &Demand<'_>) -> bool {
        self.project_id == demand.project_id
            && self.query == demand.query
            && self.stream == demand.stream
            && self.backend.client.same_connection(&demand.backend.client)
    }
}

fn worktree(s: &State) -> Option<&str> {
    let selected = s.session_actions.worktree_filter();
    if selected.is_empty() {
        return None;
    }
    crate::git::worktrees_inventory(s)?
        .trees
        .iter()
        .filter(|tree| !tree.missing)
        .find_map(|tree| {
            let directory = tree.service_directory.as_deref().unwrap_or(&tree.directory);
            (codenomad_client::same_server_path(selected, directory)
                || codenomad_client::same_server_path(selected, &tree.directory))
            .then_some(directory)
        })
}

fn demand<'a>(
    l: &'a Launcher,
    directory: Option<&'a str>,
    archived: Option<bool>,
) -> Option<Demand<'a>> {
    if !l.show_search || l.authentication_required {
        return None;
    }
    Some(Demand {
        backend: l.connection.as_ref()?,
        project_id: &l.project.as_ref()?.id,
        query: l.search.text.trim(),
        directory,
        stream: l.workspace_stream_generation,
        archived,
    })
}

fn archive_constraint(s: &State) -> Option<bool> {
    s.session_actions.archive_constraint()
}

impl Search {
    fn is_current(&self, demand: Option<&Demand<'_>>) -> bool {
        match (&self.scope, demand) {
            (None, None) => true,
            (Some(scope), Some(demand)) => {
                scope.same_query(demand)
                    && scope.directory.as_deref() == demand.directory
                    && scope.archived == demand.archived
            }
            _ => false,
        }
    }

    pub fn current_rows<'a>(s: &State, l: &'a Launcher) -> Option<&'a [Session]> {
        let search = &l.search_results;
        let demand = demand(l, worktree(s), archive_constraint(s))?;
        (search.ready && search.scope.as_ref()?.same_query(&demand)).then_some(&search.rows)
    }

    pub fn pending(s: &State, l: &Launcher) -> bool {
        let Some(demand) = demand(l, worktree(s), archive_constraint(s)) else {
            return false;
        };
        !l.search_results.is_current(Some(&demand))
            || l.search_results.result.is_some()
            || l.search_results.refresh
            || l.search_results.advance
    }

    pub fn failed(s: &State, l: &Launcher) -> bool {
        l.search_results.failed
            && l.search_results
                .is_current(demand(l, worktree(s), archive_constraint(s)).as_ref())
    }

    pub fn confirmed(s: &State, l: &Launcher) -> bool {
        l.search_results.ready && !Self::pending(s, l) && !Self::failed(s, l)
    }

    /// True once an ASCII `title_pass` has returned all title matches for the active query scope
    /// while a full scan has not yet completed (including while advancing through ID-scan pages).
    pub fn title_pass_only_complete(s: &State, l: &Launcher) -> bool {
        l.search_results.title_pass_complete
            && !l.search_results.refresh
            && demand(l, worktree(s), archive_constraint(s))
                .is_some_and(|demand| l.search_results.is_current(Some(&demand)))
    }

    /// True once all server title matches for the active query scope have been returned
    /// (either via a completed full scan, or via a completed ASCII `title_pass` including while
    /// advancing through follow-up ID-scan pages).
    pub fn exhaustive(s: &State, l: &Launcher) -> bool {
        (Self::confirmed(s, l) && !Self::can_advance(s, l)) || Self::title_pass_only_complete(s, l)
    }

    pub fn is_child(&self, id: &str) -> bool {
        self.children.contains(id)
    }

    #[cfg(test)]
    pub(crate) fn is_title_pass(&self) -> bool {
        self.title_pass
    }

    pub fn invalidate(&mut self) {
        self.result = None;
        self.failed = false;
        self.refresh = self.scope.is_some();
        self.next = None;
        self.advance = false;
        self.title_pass = false;
        self.title_pass_complete = false;
    }

    pub fn invalidate_catalogue(&mut self) {
        self.invalidate();
        self.ready = false;
        self.rows.clear();
        self.children.clear();
    }

    /// Marks the kept rows when the search restarts under another filter.
    fn note_filter(&mut self, new: Option<&Scope>) {
        self.carried |= self.scope.as_ref().zip(new).is_some_and(|(old, new)| {
            old.directory != new.directory || old.archived != new.archived
        });
    }

    /// Drops the rows the running search has not returned.
    fn keep_returned(&mut self) {
        self.rows.retain(|row| self.returned.contains(&row.id));
        self.children.retain(|id| self.returned.contains(id));
        self.carried = false;
    }

    fn has_more(&self) -> bool {
        self.next.is_some() || (self.title_pass && self.title_pass_complete)
    }

    pub fn can_advance(s: &State, l: &Launcher) -> bool {
        l.search_results.has_more()
            && l.search_results
                .is_current(demand(l, worktree(s), archive_constraint(s)).as_ref())
    }

    pub fn advance(&mut self) {
        if self.result.is_none() && self.has_more() {
            self.advance = true;
            self.reads = 0;
        }
    }

    pub fn forget_session(&mut self, id: &str) {
        self.rows.retain(|row| row.id != id);
        self.children.remove(id);
        self.invalidate();
    }

    pub fn forget_sessions(&mut self, ids: &[String], invalidate: bool) {
        if ids.is_empty() {
            return;
        }
        self.rows.retain(|row| !ids.contains(&row.id));
        for id in ids {
            self.children.remove(id);
        }
        if invalidate {
            self.invalidate();
        }
    }
}

#[cfg(test)]
pub(crate) fn receive_fixture(s: &mut State, rows: Vec<codenomad_client::catalog::Member>) {
    receive_fixture_page(s, rows, None, false);
}

#[cfg(test)]
pub(crate) fn receive_fixture_with_title_pass(
    s: &mut State,
    rows: Vec<codenomad_client::catalog::Member>,
    title_pass: bool,
) {
    receive_fixture_page(s, rows, None, title_pass);
}

#[cfg(test)]
pub(crate) fn receive_fixture_page(
    s: &mut State,
    rows: Vec<codenomad_client::catalog::Member>,
    next: Option<FilterCursor>,
    title_pass: bool,
) {
    let directory = worktree(s).map(str::to_owned);
    let archived = archive_constraint(s);
    let l = s.screen.launcher_mut().unwrap();
    let scope = Scope::capture(demand(l, directory.as_deref(), archived).unwrap());
    let archive_read = scope.backend.client.begin_session_archive_read();
    let (cancel, _cancelled) = bounded(1);
    let (out, input) = bounded(1);
    out.try_send(Ok(FilterPage { rows, next })).unwrap();
    l.search_results = Search {
        scope: Some(scope),
        result: Some((cancel, input, archive_read, false)),
        title_pass,
        ..Search::default()
    };
    assert!(poll(s));
}

#[cfg(test)]
pub(crate) fn receive_fixture_error(s: &mut State, title_pass: bool) {
    let directory = worktree(s).map(str::to_owned);
    let archived = archive_constraint(s);
    let l = s.screen.launcher_mut().unwrap();
    let scope = Scope::capture(demand(l, directory.as_deref(), archived).unwrap());
    let archive_read = scope.backend.client.begin_session_archive_read();
    let (cancel, _cancelled) = bounded(1);
    let (out, input) = bounded(1);
    out.try_send(Err("search failed".into())).unwrap();
    l.search_results = Search {
        scope: Some(scope),
        result: Some((cancel, input, archive_read, false)),
        title_pass,
        ..Search::default()
    };
    assert!(poll(s));
}

#[cfg(test)]
pub(crate) fn advance_fixture_page(
    s: &mut State,
    rows: Vec<codenomad_client::catalog::Member>,
    next: Option<FilterCursor>,
) {
    {
        let l = s.screen.launcher_mut().unwrap();
        l.search_results.advance();
    }
    assert!(poll(s));
    {
        let l = s.screen.launcher_mut().unwrap();
        let archive_read = l
            .search_results
            .scope
            .as_ref()
            .unwrap()
            .backend
            .client
            .begin_session_archive_read();
        let (cancel, _cancelled) = bounded(1);
        let (out, input) = bounded(1);
        out.try_send(Ok(FilterPage { rows, next })).unwrap();
        l.search_results.result = Some((cancel, input, archive_read, true));
    }
    assert!(poll(s));
}

#[cfg(test)]
pub(crate) fn poll_fixture(s: &mut State) -> bool {
    poll(s)
}

#[cfg(test)]
pub(crate) fn deliver_created_fixture(
    s: &mut State,
    session_id: &str,
    title: &str,
    superseded: bool,
) {
    let ticket = s.notifications.navigation_ticket();
    if superseded {
        s.notifications.supersede_navigation();
    }
    let (out, input) = bounded(1);
    let created_backend = {
        let l = s.screen.launcher_mut().unwrap();
        let backend = l.connection.clone().unwrap();
        let project = l.project.clone().unwrap();
        l.result = Some(input);
        l.pending = true;
        Backend {
            workspace: project.id,
            session: session_id.into(),
            ..backend
        }
    };
    out.try_send(Ok(super::Reply::Created(
        created_backend,
        title.into(),
        "root".into(),
        String::new(),
        None,
        Some(ticket),
        None,
    )))
    .unwrap();
    assert!(super::poll(s, &mut rune::Tx::default()));
}

#[cfg(test)]
pub(crate) fn deliver_created_unbound_fixture(s: &mut State, session_id: &str, title: &str) {
    let (out, input) = bounded(1);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.result = Some(input);
        l.pending = true;
    }
    out.try_send(Ok(super::Reply::CreatedUnbound(
        Session {
            id: session_id.into(),
            title: title.into(),
        },
        String::new(),
    )))
    .unwrap();
    assert!(super::poll(s, &mut rune::Tx::default()));
}

#[cfg(test)]
pub(crate) fn finish_pending_fixture_page(
    s: &mut State,
    rows: Vec<codenomad_client::catalog::Member>,
    next: Option<FilterCursor>,
) {
    finish_pending_fixture(s, Ok(FilterPage { rows, next }));
}

#[cfg(test)]
pub(crate) fn fail_pending_fixture_page(s: &mut State) {
    finish_pending_fixture(s, Err("search failed".into()));
}

#[cfg(test)]
fn finish_pending_fixture(s: &mut State, page: Result<FilterPage>) {
    {
        let l = s.screen.launcher_mut().unwrap();
        let append = l.search_results.result.as_ref().is_some_and(|r| r.3);
        let archive_read = l
            .search_results
            .scope
            .as_ref()
            .unwrap()
            .backend
            .client
            .begin_session_archive_read();
        let (cancel, _cancelled) = bounded(1);
        let (out, input) = bounded(1);
        out.try_send(page).unwrap();
        l.search_results.result = Some((cancel, input, archive_read, append));
    }
    assert!(poll(s));
}

pub(super) fn poll(s: &mut State) -> bool {
    let reads = s.reads.clone();
    let selected_directory = worktree(s).map(str::to_owned);
    let archived = archive_constraint(s);
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    let requested = demand(l, selected_directory.as_deref(), archived);
    let current = l.search_results.is_current(requested.as_ref());
    if l.search_results.advance || l.search_results.refresh || !current {
        let append = current && l.search_results.advance && !l.search_results.refresh;
        let continuation = append.then(|| l.search_results.next.clone()).flatten();
        let title_pass = if append {
            continuation.is_some() && l.search_results.title_pass
        } else {
            requested.as_ref().is_some_and(|scope| {
                let query = scope.query;
                query.is_ascii() && !query.is_empty() && !query.contains(['%', '_'])
            })
        };
        let keep_rows = l
            .search_results
            .scope
            .as_ref()
            .zip(requested.as_ref())
            .is_some_and(|(scope, demand)| scope.same_query(demand));
        let scope = requested.map(Scope::capture);
        if !keep_rows {
            l.search_results = Search::default();
        }
        l.search_results.note_filter(scope.as_ref());
        if let (Some(scope), Some(project)) = (scope, l.project.clone()) {
            let backend = scope.backend.clone();
            let query = scope.query.clone();
            let directory = scope.directory.clone();
            l.search_results.scope = Some(scope);
            l.search_results.failed = false;
            l.search_results.refresh = false;
            l.search_results.advance = false;
            l.search_results.title_pass = title_pass;
            if !append {
                l.search_results.next = None;
                l.search_results.title_pass_complete = false;
                l.search_results.reads = 0;
            }
            // Also the full scan "More" starts after a title search: it is a new pass.
            if continuation.is_none() {
                l.search_results.returned.clear();
            }
            let (cancel, cancelled) = bounded(1);
            let (out, input) = bounded(1);
            let archive_read = backend.client.begin_session_archive_read();
            l.search_results.result = Some((cancel, input, archive_read, append));
            let wake = l.wake.clone();
            platform::spawn(async move {
                let search = async {
                    if !append && !query.is_empty() {
                        platform::sleep(Duration::from_millis(150)).await;
                    }
                    let Some(_slot) = reads.background(&cancelled).await else {
                        return;
                    };
                    let _ = out
                        .send(
                            backend
                                .filter_sessions(
                                    &project,
                                    title_pass.then_some(query.as_str()),
                                    directory.as_deref(),
                                    archived,
                                    continuation,
                                )
                                .await,
                        )
                        .await;
                    wake();
                };
                reads::cancellable(&cancelled, search).await;
            });
        }
        return true;
    }
    let Some((_, receiver, _, _)) = &l.search_results.result else {
        return false;
    };
    let result = match receiver.try_recv() {
        Ok(result) => result,
        Err(codenomad_client::TryRecvError::Closed) => Err("search stopped".into()),
        Err(codenomad_client::TryRecvError::Empty) => return false,
    };
    let Some((_, _, archive_read, append)) = l.search_results.result.take() else {
        return false;
    };
    match result {
        Ok(FilterPage { rows, next }) => {
            let Some(scope) = &l.search_results.scope else {
                return false;
            };
            scope
                .backend
                .publish_session_search(&scope.project_id, &rows, &archive_read);
            let mut ids: HashSet<_> = l
                .search_results
                .rows
                .iter()
                .map(|row| row.id.clone())
                .collect();
            for row in rows {
                l.search_results.returned.insert(row.session.id.clone());
                if row.parent.is_some() {
                    l.search_results.children.insert(row.session.id.clone());
                }
                if ids.insert(row.session.id.clone()) {
                    l.search_results.rows.push(row.session);
                } else if let Some(existing) = l
                    .search_results
                    .rows
                    .iter_mut()
                    .find(|existing| existing.id == row.session.id)
                {
                    *existing = row.session;
                }
            }
            l.search_results.ready = true;
            l.search_results.reads = l.search_results.reads.saturating_add(1);
            if next.is_none() {
                l.search_results.title_pass_complete = l.search_results.title_pass;
                // Only a complete search can tell that an earlier row is gone.
                l.search_results.keep_returned();
            }
            l.search_results.advance = next.is_some() && l.search_results.reads < AUTO_READS;
            l.search_results.next = next;
            if l.search_results.advance {
                (l.wake)();
            }
        }
        Err(_) => {
            l.search_results.failed = true;
            // Nothing will say which rows of the previous filter still match this one.
            if l.search_results.carried {
                l.search_results.keep_returned();
            }
            #[cfg(target_arch = "wasm32")]
            if !crate::platform::pairing::required(s) {
                crate::platform::pairing::observe(s);
            }
        }
    }
    true
}

#[cfg(test)]
#[test]
fn confirmed_removal_revokes_a_reply_already_waiting_to_publish() {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let archive_read = backend.client.begin_session_archive_read();
    let (cancel, _) = bounded(1);
    let (out, input) = bounded(1);
    let row = Session {
        id: "removed".into(),
        title: "Removed session".into(),
    };
    out.try_send(Ok(FilterPage {
        rows: vec![codenomad_client::catalog::Member {
            session: row.clone(),
            directory: "/project".into(),
            parent: None,
            updated: 1,
            archived: true,
            interrupted_idle: None,
        }],
        next: None,
    }))
    .unwrap();
    let mut search = Search {
        scope: Some(Scope {
            backend,
            project_id: "project".into(),
            query: "Removed".into(),
            directory: None,
            stream: 0,
            archived: Some(true),
        }),
        result: Some((cancel, input, archive_read, false)),
        rows: vec![row],
        ..Search::default()
    };

    search.forget_session("removed");
    assert!(search.rows.is_empty());
    assert!(out.is_closed());
    assert!(search.refresh);
}
