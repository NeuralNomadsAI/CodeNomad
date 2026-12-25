use crate::platform::{
    self,
    reads::{Reads, cancellable},
};
use codenomad_client::{
    Receiver, Sender, TryRecvError, Wake,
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
    pub id: u64,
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
    // Dropping the only sender cancels both the permit wait and the request.
    _cancel: Sender<()>,
    response: Receiver<Result<ContentSearchResult>>,
    workspace: String,
    base: String,
    directory: String,
    query: String,
    case_sensitive: bool,
}

/// Scoped, cancellable project text search state for Files -> Workspace.
pub struct ContentSearch {
    pub query: TextEdit,
    pub case_sensitive: bool,
    pub results_open: bool,
    pub selected: Option<usize>,
    pub scroll: ScrollBookmark,
    last_query: String,
    directory: String,
    backend_workspace: String,
    backend_base: String,
    pending: Option<Pending>,
    settled: Option<SettledSearch>,
    error: Option<ContentSearchError>,
    next_result_id: u64,
    reads: Reads,
    wake: Wake,
}

impl ContentSearch {
    pub fn new(backend: &Backend, directory: String, reads: Reads, wake: Wake) -> Self {
        Self {
            query: TextEdit::new(""),
            case_sensitive: false,
            results_open: false,
            selected: None,
            scroll: ScrollBookmark::default(),
            last_query: String::new(),
            directory,
            backend_workspace: backend.workspace.clone(),
            backend_base: backend.base.clone(),
            pending: None,
            settled: None,
            error: None,
            next_result_id: 0,
            reads,
            wake,
        }
    }

    /// Takes over the field of a former search of this conversation: its text, caret and focus.
    pub(super) fn adopt_query(&mut self, former: Self) {
        self.query = former.query;
        self.last_query = former.last_query;
        self.case_sensitive = former.case_sensitive;
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn validation_error(&self) -> Option<ContentSearchError> {
        validate_query(&self.query.text)
    }

    pub fn can_submit(&self, ready: bool) -> bool {
        ready && !self.query.text.is_empty() && self.validation_error().is_none()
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

    fn reset_results(&mut self) {
        self.pending = None;
        self.settled = None;
        self.error = None;
        self.selected = None;
        self.results_open = false;
        self.scroll = ScrollBookmark::default();
    }

    fn cancel_inflight(&mut self) {
        self.pending = None;
        if self.settled.is_none() && self.error.is_none() {
            self.results_open = false;
        }
    }

    /// Invalidates any active search or stale results when the query text actually changed,
    /// without starting a new request automatically.
    pub fn on_query_changed(&mut self) -> bool {
        if self.query.text == self.last_query {
            return false;
        }
        self.last_query.clone_from(&self.query.text);
        let had_state = self.busy() || self.settled.is_some() || self.error.is_some();
        self.reset_results();
        had_state
    }

    /// Toggles case sensitivity and invalidates any active search or stale results
    /// without starting a new request automatically.
    pub fn toggle_case_sensitive(&mut self) {
        self.case_sensitive = !self.case_sensitive;
        self.reset_results();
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

    pub fn hide(&mut self) {
        self.scroll.retain_for_remount();
        self.cancel_inflight();
    }

    pub fn cancel(&mut self) {
        self.cancel_inflight();
    }

    pub fn clear(&mut self) {
        self.query = TextEdit::new("");
        self.last_query.clear();
        self.reset_results();
    }

    pub fn submit(&mut self, backend: &Backend, directory: &str, ready: bool) -> bool {
        if !self.can_submit(ready) {
            return false;
        }
        self.last_query.clone_from(&self.query.text);
        if self.directory != directory
            || self.backend_workspace != backend.workspace
            || self.backend_base != backend.base
        {
            self.directory = directory.to_owned();
            self.backend_workspace = backend.workspace.clone();
            self.backend_base = backend.base.clone();
            self.reset_results();
        }
        self.pending = None;
        self.error = None;
        self.results_open = true;

        let (cancel, cancelled) = bounded(1);
        let (out, response) = bounded(1);
        let workspace = backend.workspace.clone();
        let base = backend.base.clone();
        let directory = directory.to_owned();
        let query = self.query.text.clone();
        let case_sensitive = self.case_sensitive;
        self.pending = Some(Pending {
            _cancel: cancel,
            response,
            workspace,
            base,
            directory: directory.clone(),
            query: query.clone(),
            case_sensitive,
        });

        let backend = backend.clone();
        let reads = self.reads.clone();
        let wake = self.wake.clone();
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
            if let Some(result) = result
                && out.send(result).await.is_ok()
            {
                wake();
            }
        });
        true
    }

    pub fn poll(&mut self, backend: &Backend, active_directory: &str, ready: bool) -> bool {
        let Some(pending) = self.pending.as_ref() else {
            return false;
        };
        if !ready
            || pending.workspace != backend.workspace
            || pending.base != backend.base
            || pending.directory != active_directory
            || pending.query != self.query.text
            || pending.case_sensitive != self.case_sensitive
        {
            self.cancel_inflight();
            return true;
        }
        match pending.response.try_recv() {
            Ok(result) => {
                let Some(pending) = self.pending.take() else {
                    return false;
                };
                match result {
                    Ok(data) => {
                        self.next_result_id += 1;
                        self.settled = Some(SettledSearch {
                            id: self.next_result_id,
                            query: pending.query,
                            case_sensitive: pending.case_sensitive,
                            directory: pending.directory,
                            result: data,
                        });
                        self.error = None;
                    }
                    Err(error) => {
                        self.settled = None;
                        self.error = Some(ContentSearchError::from_client_error(&error));
                    }
                }
                self.selected = None;
                self.scroll = ScrollBookmark::default();
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Closed) => {
                self.cancel_inflight();
                true
            }
        }
    }

    pub fn switch_directory(&mut self, directory: String) {
        if self.directory == directory {
            return;
        }
        self.directory = directory;
        self.reset_results();
    }

    pub fn rebind_backend(&mut self, backend: &Backend, connection_changed: bool) {
        if !connection_changed
            && self.backend_workspace == backend.workspace
            && self.backend_base == backend.base
        {
            return;
        }
        self.backend_workspace = backend.workspace.clone();
        self.backend_base = backend.base.clone();
        self.reset_results();
    }

    pub fn activate(&mut self, active: bool) {
        if !active {
            self.hide();
        }
    }

    pub fn online(&mut self, online: bool) {
        if !online {
            self.cancel_inflight();
        }
    }

    pub fn stop(&mut self) {
        self.reset_results();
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
        self.reset_results();
        freed
    }
}

impl super::Ui {
    pub fn submit_content_search(&mut self) -> bool {
        if self
            .content_search
            .submit(&self.backend, self.tree.directory(), self.actions_ready())
        {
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

    pub fn open_content_search_result(
        &mut self,
        result_id: u64,
        directory: &str,
        index: usize,
    ) -> bool {
        if !self.actions_ready() || self.tree.directory() != directory {
            return false;
        }
        let Some((path, line)) = self
            .content_search
            .settled()
            .filter(|settled| {
                settled.id == result_id
                    && settled.directory == directory
                    && settled.query == self.content_search.query.text
                    && settled.case_sensitive == self.content_search.case_sensitive
            })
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
