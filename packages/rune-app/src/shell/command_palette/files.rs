//! On-demand Workspace file path search controller for the Command Palette.
use super::{
    blocked_by_higher_modal, palette_open,
    search::{PreparedQuery, QueryParse},
};
use crate::{
    State,
    files::{
        WorkspacePathTarget, path_search_query, workspace_path_matches, workspace_path_target,
    },
    platform::{self, reads::cancellable},
    strings::locale,
};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded, history::Result, prompt_catalogue::ProjectMatch,
};
use rune::Tx;
use std::{
    fmt,
    hash::{Hash, Hasher},
    rc::Rc,
    time::Duration,
};

const FILE_SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Identity-bound file entry captured from a single settled Workspace search read.
/// Carries a non-reusable monotonic read token and shared read target so selection,
/// clicks, and Enter can never transfer across checkouts or connections that happen
/// to expose the same relative path.
#[derive(Clone)]
pub(super) struct FileTarget {
    token: u64,
    target: Rc<WorkspacePathTarget>,
    path: Rc<str>,
}

impl FileTarget {
    pub(super) fn token(&self) -> u64 {
        self.token
    }

    pub(super) fn target(&self) -> &WorkspacePathTarget {
        &self.target
    }

    pub(super) fn path(&self) -> &str {
        &self.path
    }
}

impl PartialEq for FileTarget {
    fn eq(&self, other: &Self) -> bool {
        self.token == other.token
            && Rc::ptr_eq(&self.target, &other.target)
            && self.path == other.path
    }
}

impl Eq for FileTarget {}

impl Hash for FileTarget {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.token.hash(state);
        Rc::as_ptr(&self.target).hash(state);
        self.path.hash(state);
    }
}

impl fmt::Debug for FileTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileTarget")
            .field("token", &self.token)
            .field("directory", &self.target.directory)
            .field("path", &self.path)
            .finish()
    }
}

struct Pending {
    // Dropping the only sender cancels debounce, read-slot wait, and in-flight HTTP.
    _cancel: Sender<()>,
    response: Receiver<Result<Vec<ProjectMatch>>>,
    query: Rc<str>,
    target: Rc<WorkspacePathTarget>,
}

struct Settled {
    token: u64,
    query: Rc<str>,
    target: Rc<WorkspacePathTarget>,
    files: Vec<FileTarget>,
}

struct Failed {
    query: Rc<str>,
    target: Rc<WorkspacePathTarget>,
}

enum SearchPhase {
    Idle,
    Pending(Pending),
    Settled(Settled),
    Failed(Failed),
}

pub(super) struct FileSearch {
    phase: SearchPhase,
    /// Validated, normalized query cached on edit or composition end so steady-state
    /// `poll` avoids rebuilding `PreparedQuery` on every tick.
    cached_query: Option<Rc<str>>,
    cached_composing: bool,
    next_token: u64,
}

impl Default for FileSearch {
    fn default() -> Self {
        Self {
            phase: SearchPhase::Idle,
            cached_query: None,
            cached_composing: false,
            next_token: 1,
        }
    }
}

impl FileSearch {
    pub(super) fn reset(&mut self) {
        self.phase = SearchPhase::Idle;
        self.cached_query = None;
        self.cached_composing = false;
    }

    fn allocate_token(&mut self) -> u64 {
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1).max(1);
        token
    }

    fn has_visible_files(&self) -> bool {
        matches!(&self.phase, SearchPhase::Settled(settled) if !settled.files.is_empty())
    }

    #[cfg(test)]
    pub(super) fn is_pending(&self) -> bool {
        matches!(self.phase, SearchPhase::Pending(_))
    }

    pub(super) fn matching_paths<'a>(&'a self, s: &State, query: &str) -> &'a [FileTarget] {
        if blocked_by_higher_modal(s) || s.command_palette.query.is_composing() {
            return &[];
        }
        let SearchPhase::Settled(settled) = &self.phase else {
            return &[];
        };
        if path_search_query(query) != Some(settled.query.as_ref()) {
            return &[];
        }
        if !workspace_path_matches(s, &settled.target) {
            return &[];
        }
        &settled.files
    }

    pub(super) fn has_live_first_file(&self, s: &State, expected: &FileTarget) -> bool {
        if blocked_by_higher_modal(s) || s.command_palette.query.is_composing() {
            return false;
        }
        let SearchPhase::Settled(settled) = &self.phase else {
            return false;
        };
        settled.token == expected.token
            && settled.files.first() == Some(expected)
            && path_search_query(&s.command_palette.query.text) == Some(settled.query.as_ref())
            && workspace_path_matches(s, &settled.target)
    }
}

fn update_cached_query(s: &mut State) {
    let composing = s.command_palette.query.is_composing();
    let next_query = if composing {
        None
    } else {
        let raw = s.command_palette.query.text.as_str();
        if matches!(PreparedQuery::parse(locale(), raw), QueryParse::Ready(_)) {
            path_search_query(raw)
        } else {
            None
        }
    };
    let files = &mut s.command_palette.files;
    files.cached_composing = composing;
    if files.cached_query.as_deref() != next_query {
        files.cached_query = next_query.map(Rc::from);
    }
}

fn clear_phase(files: &mut FileSearch, tx: Option<&mut Tx>) -> bool {
    let had_visible = files.has_visible_files();
    files.phase = SearchPhase::Idle;
    if had_visible && let Some(tx) = tx {
        tx.instant();
    }
    had_visible
}

fn sync(s: &mut State, tx: Option<&mut Tx>) -> bool {
    if !palette_open(s) {
        let had_visible = s.command_palette.files.has_visible_files();
        s.command_palette.files.reset();
        if had_visible && let Some(tx) = tx {
            tx.instant();
        }
        return had_visible;
    }
    if s.command_palette.query.is_composing() {
        s.command_palette.files.cached_composing = true;
        s.command_palette.files.cached_query = None;
        return clear_phase(&mut s.command_palette.files, tx);
    }
    if blocked_by_higher_modal(s) {
        return clear_phase(&mut s.command_palette.files, tx);
    }
    if s.command_palette.files.cached_composing {
        update_cached_query(s);
    }
    let Some(query) = s.command_palette.files.cached_query.as_deref() else {
        return clear_phase(&mut s.command_palette.files, tx);
    };

    let phase_matches = match &s.command_palette.files.phase {
        SearchPhase::Idle => false,
        SearchPhase::Pending(pending) => {
            pending.query.as_ref() == query && workspace_path_matches(s, &pending.target)
        }
        SearchPhase::Settled(settled) => {
            settled.query.as_ref() == query && workspace_path_matches(s, &settled.target)
        }
        SearchPhase::Failed(failed) => {
            failed.query.as_ref() == query && workspace_path_matches(s, &failed.target)
        }
    };

    if phase_matches {
        let SearchPhase::Pending(pending) = &s.command_palette.files.phase else {
            return false;
        };
        let received = pending.response.try_recv();
        match received {
            Ok(Ok(matches)) => {
                let SearchPhase::Pending(pending) =
                    std::mem::replace(&mut s.command_palette.files.phase, SearchPhase::Idle)
                else {
                    return false;
                };
                let token = s.command_palette.files.allocate_token();
                let files: Vec<FileTarget> = pending
                    .target
                    .filter_matches(matches)
                    .into_iter()
                    .map(|path| FileTarget {
                        token,
                        target: Rc::clone(&pending.target),
                        path: Rc::from(path),
                    })
                    .collect();
                let has_files = !files.is_empty();
                s.command_palette.files.phase = SearchPhase::Settled(Settled {
                    token,
                    query: pending.query,
                    target: pending.target,
                    files,
                });
                if has_files && let Some(tx) = tx {
                    tx.instant();
                }
                return has_files;
            }
            Ok(Err(_)) | Err(TryRecvError::Closed) => {
                if let SearchPhase::Pending(pending) =
                    std::mem::replace(&mut s.command_palette.files.phase, SearchPhase::Idle)
                {
                    s.command_palette.files.phase = SearchPhase::Failed(Failed {
                        query: pending.query,
                        target: pending.target,
                    });
                }
                return false;
            }
            Err(TryRecvError::Empty) => return false,
        }
    }

    let had_visible = s.command_palette.files.has_visible_files();
    s.command_palette.files.phase = SearchPhase::Idle;
    let Some(target) = workspace_path_target(s) else {
        if had_visible && let Some(tx) = tx {
            tx.instant();
        }
        return had_visible;
    };
    let Some(query) = s.command_palette.files.cached_query.as_ref().map(Rc::clone) else {
        return had_visible;
    };
    let target = Rc::new(target);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let (cancel, cancelled) = bounded(1);
    let (out, response) = bounded(1);
    let backend = target.backend.clone();
    let directory = target.directory.clone();
    let search_query = query.as_ref().to_owned();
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
    s.command_palette.files.phase = SearchPhase::Pending(Pending {
        _cancel: cancel,
        response,
        query,
        target,
    });
    if had_visible && let Some(tx) = tx {
        tx.instant();
    }
    had_visible
}

pub(super) fn on_query_changed(s: &mut State) {
    update_cached_query(s);
    let _ = sync(s, None);
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    sync(s, Some(tx))
}
