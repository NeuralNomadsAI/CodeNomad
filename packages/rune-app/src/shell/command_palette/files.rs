//! On-demand Workspace file path search controller for the Command Palette.
use super::{
    blocked_by_higher_modal, palette_open,
    search::{PreparedQuery, QueryParse},
};
use crate::{
    State,
    files::{WorkspacePathTarget, path_search_query, workspace_path_target},
    platform::{self, reads::cancellable},
    strings::locale,
};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded, history::Result, prompt_catalogue::ProjectMatch,
};
use rune::Tx;
use std::{rc::Rc, time::Duration};

const FILE_SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);

struct Pending {
    // Dropping the only sender cancels debounce, read-slot wait, and in-flight HTTP.
    _cancel: Sender<()>,
    response: Receiver<Result<Vec<ProjectMatch>>>,
    query: String,
    target: WorkspacePathTarget,
}

struct Settled {
    query: String,
    target: WorkspacePathTarget,
    paths: Vec<Rc<str>>,
}

pub(super) struct FileSearch {
    pending: Option<Pending>,
    settled: Option<Settled>,
    last_requested: Option<(String, WorkspacePathTarget)>,
}

impl Default for FileSearch {
    fn default() -> Self {
        Self {
            pending: None,
            settled: None,
            last_requested: None,
        }
    }
}

impl FileSearch {
    pub(super) fn reset(&mut self) {
        self.pending = None;
        self.settled = None;
        self.last_requested = None;
    }

    pub(super) fn settled_target(&self) -> Option<WorkspacePathTarget> {
        self.settled.as_ref().map(|settled| settled.target.clone())
    }

    #[cfg(test)]
    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn matching_paths<'a>(&'a self, s: &State, query: &str) -> &'a [Rc<str>] {
        if blocked_by_higher_modal(s) || s.command_palette.query.is_composing() {
            return &[];
        }
        let Some(normalized) = path_search_query(query) else {
            return &[];
        };
        let Some(settled) = &self.settled else {
            return &[];
        };
        if settled.query != normalized {
            return &[];
        }
        let Some(current) = workspace_path_target(s) else {
            return &[];
        };
        if !settled.target.same_identity(&current) {
            return &[];
        }
        &settled.paths
    }
}

fn resolve_request(s: &State) -> Option<(String, WorkspacePathTarget)> {
    if !palette_open(s) || blocked_by_higher_modal(s) || s.command_palette.query.is_composing() {
        return None;
    }
    let raw = s.command_palette.query.text.as_str();
    if !matches!(PreparedQuery::parse(locale(), raw), QueryParse::Ready(_)) {
        return None;
    }
    let query = path_search_query(raw)?;
    let target = workspace_path_target(s)?;
    Some((query.to_owned(), target))
}

fn sync(s: &mut State, tx: Option<&mut Tx>) -> bool {
    let Some((query, target)) = resolve_request(s) else {
        let had_visible = s.command_palette.files.settled.is_some();
        s.command_palette.files.reset();
        if had_visible && let Some(tx) = tx {
            tx.instant();
        }
        return had_visible;
    };
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let files = &mut s.command_palette.files;
    let mut changed = false;

    if files
        .settled
        .as_ref()
        .is_some_and(|settled| settled.query != query || !settled.target.same_identity(&target))
    {
        files.settled = None;
        changed = true;
    }
    if files
        .pending
        .as_ref()
        .is_some_and(|pending| pending.query != query || !pending.target.same_identity(&target))
    {
        files.pending = None;
    }

    match files
        .pending
        .as_ref()
        .map(|pending| pending.response.try_recv())
    {
        Some(Ok(Ok(matches))) => {
            if let Some(pending) = files.pending.take() {
                let paths: Vec<Rc<str>> = pending
                    .target
                    .filter_matches(matches)
                    .into_iter()
                    .map(Rc::from)
                    .collect();
                let has_paths = !paths.is_empty();
                files.settled = Some(Settled {
                    query: pending.query,
                    target: pending.target,
                    paths,
                });
                changed |= has_paths;
            }
        }
        Some(Ok(Err(_)) | Err(TryRecvError::Closed)) => {
            files.pending = None;
        }
        Some(Err(TryRecvError::Empty)) | None => {}
    }

    let already_requested =
        files
            .last_requested
            .as_ref()
            .is_some_and(|(last_query, last_target)| {
                last_query == &query && last_target.same_identity(&target)
            });
    if files.pending.is_none() && !already_requested {
        files.last_requested = Some((query.clone(), target.clone()));
        let (cancel, cancelled) = bounded(1);
        let (out, response) = bounded(1);
        let backend = target.backend.clone();
        let directory = target.directory.clone();
        let search_query = query.clone();
        platform::spawn(async move {
            if cancellable(&cancelled, platform::sleep(FILE_SEARCH_DEBOUNCE))
                .await
                .is_none()
            {
                return;
            }
            let Some(_slot) = reads.visible(&cancelled).await else {
                return;
            };
            let Some(result) =
                cancellable(&cancelled, backend.prompt_files(&directory, &search_query)).await
            else {
                return;
            };
            if out.send(result).await.is_ok() {
                wake();
            }
        });
        files.pending = Some(Pending {
            _cancel: cancel,
            response,
            query,
            target,
        });
    }

    if changed && let Some(tx) = tx {
        tx.instant();
    }
    changed
}

pub(super) fn on_query_changed(s: &mut State) {
    let _ = sync(s, None);
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    sync(s, Some(tx))
}
