use crate::platform::{
    self,
    reads::{Reads, cancellable},
};
use codenomad_client::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    files::{ContentSearchResult, FileError, MAX_CONTENT_SEARCH_QUERY_BYTES},
    history::{Error, Result},
};
use rune::TextEdit;
use rune_theme_codenomad::{markdown::bare_paths::FileLineTarget, primitives::ScrollBookmark};

/// Default per-request line limit for Workspace project text search.
pub const CONTENT_SEARCH_LIMIT: usize = 100;

/// Typed errors surfaced by Workspace project file content search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentSearchError {
    QueryTooLong,
    MultilineQuery,
    Unavailable,
    WorkspaceUnavailable,
    AccessDenied,
    Unauthorized,
    InvalidQuery,
    Transport,
    UnexpectedResponse,
    Failed,
}

impl ContentSearchError {
    pub fn from_client_error(error: &Error) -> Self {
        match error.downcast_ref::<FileError>() {
            Some(FileError::Unavailable) => Self::Unavailable,
            Some(FileError::WorkspaceUnavailable) => Self::WorkspaceUnavailable,
            Some(FileError::AccessDenied) => Self::AccessDenied,
            Some(FileError::Unauthorized) => Self::Unauthorized,
            Some(FileError::InvalidRequest) => Self::InvalidQuery,
            Some(FileError::Transport) => Self::Transport,
            Some(FileError::UnexpectedResponse) => Self::UnexpectedResponse,
            Some(
                FileError::NotFound
                | FileError::TooLarge
                | FileError::Conflict
                | FileError::InvalidEncoding
                | FileError::Server,
            )
            | None => Self::Failed,
        }
    }

    pub const fn message_key(self) -> &'static str {
        match self {
            Self::QueryTooLong => "files.contentSearch.error.tooLong",
            Self::MultilineQuery => "files.contentSearch.error.singleLine",
            Self::Unavailable => "files.contentSearch.error.unavailable",
            Self::WorkspaceUnavailable => "files.contentSearch.error.workspaceUnavailable",
            Self::AccessDenied => "files.contentSearch.error.accessDenied",
            Self::Unauthorized => "files.contentSearch.error.unauthorized",
            Self::InvalidQuery => "files.contentSearch.error.invalidQuery",
            Self::Transport => "files.contentSearch.error.transport",
            Self::UnexpectedResponse => "files.contentSearch.error.unexpectedResponse",
            Self::Failed => "files.contentSearch.error.failed",
        }
    }

    pub const fn is_retryable(self) -> bool {
        !matches!(
            self,
            Self::QueryTooLong | Self::MultilineQuery | Self::InvalidQuery
        )
    }
}

/// Validates a literal single-line UTF-8 content search query without trimming spaces.
pub fn validate_query(query: &str) -> Option<ContentSearchError> {
    if query.contains(['\r', '\n', '\0']) {
        return Some(ContentSearchError::MultilineQuery);
    }
    if query.len() > MAX_CONTENT_SEARCH_QUERY_BYTES {
        return Some(ContentSearchError::QueryTooLong);
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettledSearch {
    pub query: String,
    pub case_sensitive: bool,
    pub directory: String,
    pub result: ContentSearchResult,
}

impl SettledSearch {
    fn retained_bytes(&self) -> usize {
        let items: usize = self
            .result
            .items
            .iter()
            .map(|item| {
                item.path
                    .len()
                    .saturating_add(item.text.len())
                    .saturating_add(
                        item.submatches
                            .len()
                            .saturating_mul(size_of::<std::ops::Range<usize>>()),
                    )
                    .saturating_add(size_of::<codenomad_client::files::ContentMatch>())
            })
            .sum();
        self.query
            .len()
            .saturating_add(self.directory.len())
            .saturating_add(items)
    }
}

struct Pending {
    id: u64,
    cancel: Sender<()>,
}

struct Response {
    id: u64,
    generation: u64,
    workspace: String,
    base: String,
    directory: String,
    query: String,
    case_sensitive: bool,
    result: Result<ContentSearchResult>,
}

/// Scoped, cancellable project text search state for Files -> Workspace.
pub struct ContentSearch {
    pub query: TextEdit,
    pub case_sensitive: bool,
    pub results_open: bool,
    pub selected: Option<usize>,
    pub scroll: ScrollBookmark,
    directory: String,
    backend_workspace: String,
    backend_base: String,
    pending: Option<Pending>,
    settled: Option<SettledSearch>,
    error: Option<ContentSearchError>,
    sequence: u64,
    generation: u64,
    incoming: Receiver<Response>,
    out: Sender<Response>,
    reads: Reads,
    wake: Wake,
}

impl ContentSearch {
    pub fn new(backend: &Backend, directory: String, reads: Reads, wake: Wake) -> Self {
        let (out, incoming) = bounded(8);
        Self {
            query: TextEdit::new(""),
            case_sensitive: false,
            results_open: false,
            selected: None,
            scroll: ScrollBookmark::default(),
            directory,
            backend_workspace: backend.workspace.clone(),
            backend_base: backend.base.clone(),
            pending: None,
            settled: None,
            error: None,
            sequence: 0,
            generation: 0,
            incoming,
            out,
            reads,
            wake,
        }
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn validation_error(&self) -> Option<ContentSearchError> {
        validate_query(&self.query.text)
    }

    pub fn can_submit(&self, online: bool, stopped: bool) -> bool {
        online && !stopped && !self.query.text.is_empty() && self.validation_error().is_none()
    }

    pub fn settled(&self) -> Option<&SettledSearch> {
        self.settled.as_ref()
    }

    pub fn result(&self) -> Option<&ContentSearchResult> {
        self.settled.as_ref().map(|settled| &settled.result)
    }

    pub fn error(&self) -> Option<ContentSearchError> {
        self.error
    }

    pub fn shows_results_pane(&self) -> bool {
        self.results_open && (self.busy() || self.settled.is_some() || self.error.is_some())
    }

    pub fn has_saved_results(&self) -> bool {
        self.settled.is_some()
    }

    pub fn has_clearable_state(&self) -> bool {
        !self.query.text.is_empty() || self.busy() || self.settled.is_some() || self.error.is_some()
    }

    pub fn toggle_case_sensitive(&mut self) {
        self.case_sensitive = !self.case_sensitive;
    }

    pub fn show_files(&mut self) {
        self.scroll.retain_for_remount();
        self.results_open = false;
    }

    pub fn show_results(&mut self) {
        if self.busy() || self.settled.is_some() || self.error.is_some() {
            self.results_open = true;
        }
    }

    pub fn retain_scroll(&mut self) {
        self.scroll.retain_for_remount();
    }

    fn cancel_pending(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancel.close();
        }
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn cancel(&mut self) {
        self.cancel_pending();
        if self.settled.is_none() && self.error.is_none() {
            self.results_open = false;
        }
    }

    pub fn clear(&mut self) {
        self.cancel_pending();
        self.query = TextEdit::new("");
        self.settled = None;
        self.error = None;
        self.selected = None;
        self.results_open = false;
        self.scroll = ScrollBookmark::default();
    }

    pub fn submit(
        &mut self,
        backend: &Backend,
        directory: &str,
        online: bool,
        stopped: bool,
    ) -> bool {
        if !self.can_submit(online, stopped) {
            return false;
        }
        if self.directory != directory
            || self.backend_workspace != backend.workspace
            || self.backend_base != backend.base
        {
            self.settled = None;
            self.error = None;
            self.selected = None;
            self.scroll = ScrollBookmark::default();
            self.directory = directory.to_owned();
            self.backend_workspace = backend.workspace.clone();
            self.backend_base = backend.base.clone();
        }
        self.cancel_pending();
        self.sequence += 1;
        let id = self.sequence;
        let generation = self.generation;
        let (cancel, cancelled) = bounded(1);
        self.pending = Some(Pending { id, cancel });
        self.error = None;
        self.results_open = true;

        let backend = backend.clone();
        let reads = self.reads.clone();
        let out = self.out.clone();
        let wake = self.wake.clone();
        let workspace = backend.workspace.clone();
        let base = backend.base.clone();
        let directory = directory.to_owned();
        let query = self.query.text.clone();
        let case_sensitive = self.case_sensitive;
        platform::spawn(async move {
            let result = cancellable(&cancelled, async {
                let _slot = reads.visible(&cancelled).await?;
                Some(
                    backend
                        .search_file_contents(
                            &directory,
                            &query,
                            case_sensitive,
                            CONTENT_SEARCH_LIMIT,
                        )
                        .await,
                )
            })
            .await
            .flatten();
            if let Some(result) = result {
                let response = Response {
                    id,
                    generation,
                    workspace,
                    base,
                    directory,
                    query,
                    case_sensitive,
                    result,
                };
                if out.send(response).await.is_ok() {
                    wake();
                }
            }
        });
        true
    }

    pub fn poll(
        &mut self,
        backend: &Backend,
        active_directory: &str,
        online: bool,
        stopped: bool,
    ) -> bool {
        let mut changed = false;
        for _ in 0..8 {
            let Ok(response) = self.incoming.try_recv() else {
                break;
            };
            if stopped
                || !online
                || self.pending.as_ref().map(|pending| pending.id) != Some(response.id)
                || response.generation != self.generation
                || response.workspace != backend.workspace
                || response.base != backend.base
                || response.directory != active_directory
            {
                continue;
            }
            self.pending = None;
            match response.result {
                Ok(result) => {
                    self.settled = Some(SettledSearch {
                        query: response.query,
                        case_sensitive: response.case_sensitive,
                        directory: response.directory,
                        result,
                    });
                    self.error = None;
                    self.selected = None;
                    self.scroll = ScrollBookmark::default();
                }
                Err(error) => {
                    self.settled = None;
                    self.error = Some(ContentSearchError::from_client_error(&error));
                    self.selected = None;
                    self.scroll = ScrollBookmark::default();
                }
            }
            changed = true;
        }
        if !self.incoming.is_empty() {
            (self.wake)();
        }
        changed
    }

    pub fn switch_directory(&mut self, directory: String) {
        if self.directory == directory {
            return;
        }
        self.cancel_pending();
        self.directory = directory;
        self.settled = None;
        self.error = None;
        self.selected = None;
        self.results_open = false;
        self.scroll = ScrollBookmark::default();
    }

    pub fn rebind_backend(&mut self, backend: &Backend, connection_changed: bool) {
        if !connection_changed
            && self.backend_workspace == backend.workspace
            && self.backend_base == backend.base
        {
            return;
        }
        self.cancel_pending();
        self.backend_workspace = backend.workspace.clone();
        self.backend_base = backend.base.clone();
        self.settled = None;
        self.error = None;
        self.selected = None;
        self.results_open = false;
        self.scroll = ScrollBookmark::default();
    }

    pub fn activate(&mut self, active: bool) {
        if !active {
            self.scroll.retain_for_remount();
            if self.busy() {
                self.cancel();
            }
        }
    }

    pub fn online(&mut self, online: bool) {
        if !online && self.busy() {
            self.cancel();
        }
    }

    pub fn stop(&mut self) {
        self.cancel_pending();
        self.settled = None;
        self.error = None;
        self.selected = None;
        self.results_open = false;
        self.scroll = ScrollBookmark::default();
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.settled
            .as_ref()
            .map_or(0, SettledSearch::retained_bytes)
    }

    pub(crate) fn evict_results(&mut self) -> usize {
        let freed = self.retained_bytes();
        if freed == 0 {
            return 0;
        }
        self.cancel_pending();
        self.settled = None;
        self.error = None;
        self.selected = None;
        self.results_open = false;
        self.scroll = ScrollBookmark::default();
        freed
    }
}

impl Drop for ContentSearch {
    fn drop(&mut self) {
        self.cancel_pending();
    }
}

impl super::Ui {
    pub fn submit_content_search(&mut self) -> bool {
        if self.content_search.submit(
            &self.backend,
            self.tree.directory(),
            self.is_online(),
            self.stopped,
        ) {
            self.tree_scroll.retain_for_remount();
            return true;
        }
        false
    }

    pub fn cancel_content_search(&mut self) {
        self.content_search.cancel();
    }

    pub fn clear_content_search(&mut self) {
        self.content_search.clear();
    }

    pub fn open_content_search_result(&mut self, directory: &str, index: usize) -> bool {
        if self.stopped || self.tree.directory() != directory {
            return false;
        }
        let Some((path, line)) = self
            .content_search
            .settled()
            .filter(|settled| settled.directory == directory)
            .and_then(|settled| settled.result.items.get(index))
            .map(|item| (item.path.clone(), item.line))
        else {
            return false;
        };
        if self.tree.is_protected_git_path(&path) {
            return false;
        }
        self.content_search.selected = Some(index);
        self.open_at(
            directory.to_owned(),
            path,
            false,
            Some(FileLineTarget {
                start_line: line,
                start_col: None,
                end_line: None,
            }),
        )
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
