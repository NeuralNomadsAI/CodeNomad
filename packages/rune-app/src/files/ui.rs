use super::{
    document::{editor::Editor, store::Store},
    reader::Reader,
    request::Read,
    state::Tree,
};
use crate::platform::{self, collation::Collation, reads::Reads};
use codenomad_client::{
    Receiver, Sender, Wake, backend::Backend, bounded, files::Entry, history::Result,
    transport::WorkspaceEvent,
};
use std::collections::BTreeSet;

type Changes = Option<BTreeSet<(String, String)>>;

pub struct Row {
    pub entry: Entry,
    pub parent: String,
    pub depth: usize,
    pub expanded: Option<bool>,
    pub pos_in_set: usize,
    pub set_size: usize,
    pub busy: bool,
}
pub struct Ui {
    pub(super) pictures: Box<super::markdown_images::Pictures>,
    pub presentation: Box<super::presentation::Presentation>,
    pub document: Box<Editor>,
    pub reader: Box<Reader>,
    pub tree: Box<Tree>,
    pub rows: Vec<Row>,
    pub(super) rows_version: u64,
    pub panel: bool,
    pub(super) shell_managed: bool,
    pub(super) tree_scroll: rune_theme_codenomad::primitives::ScrollBookmark,
    pub(super) local: bool,
    pub(super) actions: Box<super::view::Actions>,
    pub host_width: Option<f32>,
    pub(super) reader_width: Option<f32>,
    pub(super) detached: bool,
    pub(super) backend: Backend,
    reads: Reads,
    collation: std::result::Result<Collation, String>,
    incoming: Receiver<(Read, Result<Vec<Entry>>)>,
    out: Sender<(Read, Result<Vec<Entry>>)>,
    pub(super) wake: Wake,
    active: bool,
    online: bool,
    due: Option<f64>,
    clock: f64,
    last_passive: Option<f64>,
    pending: Option<(f64, Changes)>,
    session_preview: bool,
    rendered_format: bool,
    pub stopped: bool,
}
impl Ui {
    pub(crate) fn workspace_id(&self) -> &str {
        &self.backend.workspace
    }

    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
    pub(crate) fn fixture_backend(&self) -> Backend {
        self.backend.clone()
    }

    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
    pub(crate) fn set_shell_managed(&mut self, managed: bool) {
        self.shell_managed = managed;
    }

    pub(crate) fn is_online(&self) -> bool {
        self.online
    }

    pub(crate) fn retained_bytes(
        &self,
        seen_file_drafts: &mut std::collections::HashSet<usize>,
    ) -> usize {
        self.reader
            .retained_bytes()
            .saturating_add(self.presentation.retained_bytes())
            .saturating_add(self.document.clean_retained_bytes(seen_file_drafts))
            .saturating_add(self.pictures.retained_bytes())
            .saturating_add(self.tree.retained_bytes())
            .saturating_add(self.rows.len().saturating_mul(size_of::<Row>()))
    }

    pub(crate) fn evictable_inactive_bytes(&self) -> usize {
        let reader = if self.document.has_unsaved_edits() {
            0
        } else {
            self.reader
                .retained_bytes()
                .saturating_add(self.document.clean_evictable_bytes())
        };
        reader
            .saturating_add(self.presentation.retained_bytes())
            .saturating_add(self.pictures.retained_bytes())
            .saturating_add(self.tree.retained_bytes())
            .saturating_add(self.rows.len().saturating_mul(size_of::<Row>()))
    }

    pub(crate) fn evict_cached_worktrees(&mut self) -> usize {
        self.tree.evict_cached_worktrees()
    }

    pub(crate) fn evict_inactive_caches(&mut self) -> usize {
        let mut freed = self.pictures.evict();
        freed = freed.saturating_add(self.presentation.evict_image(self.wake.clone()));
        freed = freed.saturating_add(self.tree.evict_listings());
        freed = freed.saturating_add(self.rows.len().saturating_mul(size_of::<Row>()));
        self.rows.clear();
        self.rows_version = self.rows_version.wrapping_add(1);
        if !self.document.has_unsaved_edits() {
            freed = freed.saturating_add(self.document.evict_clean_buffers());
            freed = freed.saturating_add(self.reader.evict_preview());
        }
        freed
    }

    pub(crate) fn uses_connection(&self, backend: &Backend) -> bool {
        self.backend.client.same_connection(&backend.client)
    }

    pub(crate) fn same_server_identity(&self, backend: &Backend) -> bool {
        let previous = self.backend.client.server_identity();
        previous.is_some() && previous == backend.client.server_identity()
    }

    pub fn new(backend: Backend, directory: String, reads: Reads, wake: Wake) -> Self {
        let (out, incoming) = bounded(16);
        let mut tree = Box::new(Tree::new(directory));
        tree.bind(&backend.client);
        Self {
            pictures: Box::new(super::markdown_images::Pictures::new(wake.clone())),
            presentation: Box::new(super::presentation::Presentation::new(wake.clone())),
            document: Box::new(Editor::new(
                backend.clone(),
                Store::default(),
                backend.workspace.clone(),
                wake.clone(),
            )),
            reader: Box::new(Reader::new(backend.clone(), reads.clone(), wake.clone())),
            tree,
            rows: vec![],
            rows_version: 0,
            panel: false,
            shell_managed: false,
            tree_scroll: Default::default(),
            local: false,
            actions: Default::default(),
            host_width: None,
            reader_width: None,
            detached: false,
            backend,
            reads,
            collation: Collation::try_default(),
            incoming,
            out,
            wake,
            active: true,
            online: false,
            due: None,
            clock: 0.0,
            last_passive: None,
            pending: None,
            session_preview: false,
            rendered_format: false,
            stopped: false,
        }
    }
    pub(crate) fn with_shell(mut self, local: bool) -> Self {
        self.shell_managed = true;
        self.local = local;
        self
    }
    pub(super) fn tree_visible(&self) -> bool {
        if self.shell_managed {
            self.panel
        } else {
            self.drawer().pinned
        }
    }
    pub(super) fn actions_ready(&self) -> bool {
        self.tree_visible() && self.active && self.online && !self.stopped
    }
    pub fn activate(&mut self, active: bool) {
        let was_active = self.active;
        self.active = active;
        if !active {
            self.host_width = None;
            self.reader_width = None;
            self.tree_scroll.retain_for_remount();
            self.presentation.rendered_scroll.retain_for_remount();
            self.pictures.suspend();
            self.actions.revoke();
        } else if !was_active {
            self.presentation.rendered_scroll.retain_for_remount();
        }
        self.document.activate(active);
        self.reader.activate(active);
        self.demand();
    }
    pub fn show(&mut self, show: bool) {
        if self.panel == show {
            return;
        }
        if !show {
            self.tree_scroll.retain_for_remount();
        }
        self.panel = show;
        self.demand();
    }
    pub fn browse(&mut self, directory: String) {
        if self.tree.directory() != directory {
            self.actions.revoke();
            self.tree_scroll = Default::default();
            if !self.session_preview() {
                self.close_reader();
            }
            self.tree.switch(directory);
            self.demand();
        }
    }

    pub(crate) fn has_docked_preview(&self) -> bool {
        !self.detached && self.reader.target().is_some()
    }
    pub(crate) fn session_preview(&self) -> bool {
        self.session_preview && self.reader.target().is_some()
    }
    pub fn drawer(&self) -> super::layout::Drawer {
        super::layout::resolve(self.host_width.unwrap_or(0.0), self.panel)
    }
    pub fn detach_session(&mut self) {
        self.close_reader();
        self.backend.session.clear();
    }
    pub fn rebind_session(&mut self, backend: &Backend) {
        let renewed = !self.uses_connection(backend);
        self.switch_session(backend);
        if !backend.session.is_empty() {
            self.online(false);
        }
        if renewed {
            self.actions.revoke();
            self.tree.invalidate_all();
            self.pending = None;
            self.demand();
        }
    }
    pub(crate) fn switch_session(&mut self, backend: &Backend) {
        self.close_reader();
        self.backend = backend.clone();
        self.tree.bind(&backend.client);
        self.reader.rebind_session(backend);
        self.document.rebind_session(backend);
    }
    pub fn online(&mut self, online: bool) {
        if !online {
            self.pictures.suspend();
        }
        self.document.online(online && !self.stopped);
        self.reader.online(online && !self.stopped);
        if self.online == online {
            return;
        }
        if online {
            self.tree.invalidate_all();
            self.pending = None;
        } else {
            self.actions.revoke();
        }
        self.online = online;
        self.demand();
    }
    fn demand(&mut self) {
        self.tree.activate(self.actions_ready());
        self.due = Some(0.0);
        self.snapshot();
    }
    pub fn event(&mut self, event: WorkspaceEvent) {
        match event {
            WorkspaceEvent::SessionMoved {
                workspace_id,
                session_id,
            } if workspace_id == self.backend.workspace && session_id == self.backend.session => {
                self.close_reader();
            }
            WorkspaceEvent::UiPreferencesChanged if !self.stopped => {
                self.tree.invalidate_all();
                self.pending = None;
                self.due = Some(0.0);
            }
            WorkspaceEvent::NativeFilesystemChanged { workspace_id }
            | WorkspaceEvent::WorktreesChanged { workspace_id }
                if workspace_id == self.backend.workspace && !self.stopped =>
            {
                let due = self
                    .last_passive
                    .map_or(self.clock + 0.1, |last| (last + 5.0).max(self.clock + 0.1));
                let (_, pending) = self.pending.get_or_insert_with(|| (due, None));
                *pending = None;
            }
            WorkspaceEvent::FilesChanged {
                workspace_id,
                changes,
            } if workspace_id == self.backend.workspace && !self.stopped && !changes.is_empty() => {
                let due = self
                    .last_passive
                    .map_or(self.clock + 0.1, |last| (last + 5.0).max(self.clock + 0.1));
                let (_, pending) = self
                    .pending
                    .get_or_insert_with(|| (due, Some(BTreeSet::new())));
                if let Some(paths) = pending {
                    paths.extend(
                        changes
                            .into_iter()
                            .map(|change| (change.directory, change.path)),
                    );
                    if paths.len() > 1024 {
                        *pending = None;
                    }
                }
            }
            WorkspaceEvent::Stopped { workspace_id, .. }
                if workspace_id == self.backend.workspace =>
            {
                self.tree.close();
                self.close_reader();
                self.pending = None;
                self.stopped = true;
                self.actions.revoke();
                self.snapshot();
            }
            _ => {}
        }
    }
    pub(super) fn listing_errors(
        &self,
    ) -> impl Iterator<Item = (&str, &codenomad_client::history::Error)> {
        self.tree.errors().iter().filter_map(|(path, error)| {
            self.listing_visible(path).then_some((path.as_str(), error))
        })
    }
    fn listing_visible(&self, path: &str) -> bool {
        path == "."
            || self
                .rows
                .iter()
                .any(|row| row.expanded.is_some() && row.entry.path == path)
    }
    pub(super) fn retry_listing(&mut self, directory: &str, path: &str) {
        if !self.stopped
            && directory == self.tree.directory()
            && self.listing_visible(path)
            && self.tree.errors().contains_key(path)
        {
            self.refresh(Some(path));
        }
    }
    pub fn refresh(&mut self, path: Option<&str>) {
        if let Some(path) = path {
            if let Some(read) = self.tree.load(path, true) {
                self.launch(vec![read]);
            }
        } else {
            self.tree.refresh(true);
            self.reader.refresh();
            self.due = Some(0.0);
        }
    }
    pub fn select(&mut self, path: String, toggle: bool) {
        self.tree.select(path.clone());
        if toggle {
            let mut requests = self.tree.toggle(&path);
            // Collapsing can cancel the last read blocking a queued refresh.
            if requests.is_empty() && self.due.is_none() {
                requests = self.tree.take_refresh();
            }
            self.launch(requests);
        }
    }
    pub(super) fn sync_tree_focus(&mut self, tx: &mut rune::Tx) -> bool {
        if self.stopped || !self.active || !self.tree_visible() {
            return false;
        }
        // Rune polls before input and has no element focus callback. Read the resulting
        // focus once on the next frame, leaving Tab order and scrolling to Rune.
        if tx.input_waiting() {
            tx.wake_after(std::time::Duration::ZERO);
        }
        let Some(path) = tx.focused().and_then(|key| key.strip_prefix("file-row-")) else {
            return false;
        };
        if self.tree.selected() == Some(path) || !self.rows.iter().any(|row| row.entry.path == path)
        {
            return false;
        }
        self.tree.select(path.into());
        true
    }

    pub fn navigate_event(
        &mut self,
        path: &str,
        event: &rune::KeyEvent,
        rtl: bool,
        tx: &mut rune::Tx,
    ) -> bool {
        use rune_theme_codenomad::workspace_tree::{TreeNavAction, TreeNodeState, decode_tree_key};
        let Some(index) = self.rows.iter().position(|row| row.entry.path == path) else {
            return false;
        };
        let row = &self.rows[index];
        let action = decode_tree_key(event, self.rows.len(), Some(index), 10, false, rtl, |r| {
            let current = &self.rows[r];
            let has_visible_children = self
                .rows
                .get(r + 1)
                .is_some_and(|child| child.parent == current.entry.path);
            let parent_row = (current.parent != ".")
                .then(|| {
                    self.rows
                        .iter()
                        .position(|cand| cand.entry.path == current.parent)
                })
                .flatten();
            TreeNodeState {
                is_branch: current.expanded.is_some(),
                expanded: current.expanded == Some(true),
                has_visible_children,
                parent_row,
            }
        });
        match action {
            TreeNavAction::Activate { .. } => {
                if !tx.key_repeat() {
                    self.select(path.into(), row.expanded.is_some());
                }
                true
            }
            TreeNavAction::Expand { .. } | TreeNavAction::Collapse { .. } => {
                if !tx.key_repeat() {
                    self.select(path.into(), true);
                }
                true
            }
            TreeNavAction::Move { row: target, .. } => {
                let next = self.rows[target].entry.path.clone();
                self.focus_row(next, tx);
                true
            }
            TreeNavAction::Consume => {
                let forward = if rtl {
                    rune::Key::Left
                } else {
                    rune::Key::Right
                };
                !(row.expanded.is_none() && event.key == forward)
            }
            TreeNavAction::Ignored | TreeNavAction::SelectAll | TreeNavAction::TypeAhead(_) => {
                false
            }
        }
    }
    fn focus_row(&mut self, path: String, tx: &mut rune::Tx) {
        let key = format!("file-row-{path}");
        tx.focus_when_shown(&key, true);
        tx.scroll_into_view_in("workspace-tree-scroll", key);
        self.tree.select(path);
    }
    pub(super) fn previews(&self, path: &str) -> bool {
        self.reader
            .target()
            .is_some_and(|target| target.directory == self.tree.directory() && target.path == path)
    }
    pub(super) fn toggle_preview(&mut self, directory: &str, path: &str) -> Option<bool> {
        if self.stopped
            || self.tree.directory() != directory
            || self.tree.is_protected_git_path(path)
        {
            return None;
        }
        if self.previews(path) {
            self.close_reader();
            Some(false)
        } else {
            self.open(path.into());
            Some(true)
        }
    }
    pub(crate) fn active_scroll_y(&self) -> u32 {
        let y = if !self.presentation.source && self.rendered_format {
            self.presentation.rendered_scroll.scroll_y()
        } else {
            self.document.source_viewport().captured_scroll()[1]
        };
        if y.is_finite() && y > 0.0 {
            y.round().min(u32::MAX as f32) as u32
        } else {
            0
        }
    }

    pub(crate) fn open_restored(
        &mut self,
        directory: String,
        path: String,
        session_preview: bool,
        source: bool,
        scroll_y: u32,
    ) -> bool {
        let uses_rendered = !source
            && matches!(
                super::document::text_format(&path),
                super::document::Format::Markdown | super::document::Format::Mermaid
            );
        if !self.open_at(directory, path, session_preview, None) {
            return false;
        }
        self.presentation.source = source;
        if scroll_y > 0 {
            let y = scroll_y as f32;
            if uses_rendered {
                self.presentation.rendered_scroll.set_for_remount(y);
            } else {
                self.document.set_initial_scroll_y(y);
            }
        }
        true
    }

    pub fn open(&mut self, path: String) {
        self.open_at(self.tree.directory().into(), path, false, None);
    }

    pub(super) fn open_session_path_at(
        &mut self,
        directory: String,
        path: String,
        line_target: Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
    ) -> bool {
        self.open_at(directory, path, true, line_target)
    }

    /// Opens a linked document inside the current reader, keeping the reader's
    /// session-preview kind unchanged.
    pub(super) fn open_reader_path_at(
        &mut self,
        directory: String,
        path: String,
        line_target: Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
    ) -> bool {
        self.open_at(directory, path, self.session_preview, line_target)
    }

    fn open_at(
        &mut self,
        directory: String,
        path: String,
        session_preview: bool,
        line_target: Option<rune_theme_codenomad::markdown::bare_paths::FileLineTarget>,
    ) -> bool {
        if !self.stopped {
            self.session_preview = session_preview;
            self.rendered_format = matches!(
                super::document::text_format(&path),
                super::document::Format::Markdown | super::document::Format::Mermaid
            );
            self.pictures.suspend();
            self.presentation.reset();
            if line_target.is_some() {
                self.presentation.source = true;
            }
            self.document
                .open_at(directory.clone(), path.clone(), line_target);
            self.reader.open(directory, path);
            return true;
        }
        false
    }
    pub fn reader_link(&mut self, href: &str, tx: &mut rune::Tx) {
        super::links::open(self, href, tx);
    }
    pub fn close_reader(&mut self) {
        self.detached = false;
        self.session_preview = false;
        self.rendered_format = false;
        self.pictures.suspend();
        self.presentation.reset();
        self.document.close();
        self.reader.close();
    }
    pub fn with_documents(mut self, store: Store, instance: String) -> Self {
        self.document = Box::new(Editor::new(
            self.backend.clone(),
            store,
            instance,
            self.wake.clone(),
        ));
        self
    }
    pub(super) fn with_draft_project(mut self, project: crate::catalog::Project) -> Self {
        self.document.set_project(project);
        self
    }
    pub fn save_document(&mut self, scope: u64) {
        self.document.save(scope, &mut self.reader);
    }
    pub(super) fn document_kind(&self) -> Option<super::presentation::Kind> {
        use super::presentation::Kind;
        self.reader
            .target()
            .filter(|_| self.document.editable())
            .map(|target| Kind::Text(super::document::text_format(&target.path)))
            .or(self.presentation.kind)
    }
    pub fn refresh_document(&mut self, scope: u64) {
        self.document.refresh(scope, &mut self.reader);
    }
    pub fn confirm_document(&mut self, id: u64, accepted: bool) {
        self.document.confirm(id, accepted, &mut self.reader);
    }
    pub(crate) fn observe_document_write(&mut self) -> bool {
        if self.document.take_write() && !self.stopped {
            self.tree.invalidate_all();
            self.pending = None;
            self.due = Some(0.0);
            return true;
        }
        false
    }
    #[cfg(test)]
    pub(crate) fn fixture_mark_written(&mut self) {
        self.document.mark_written_for_test();
    }
    pub(super) fn clock(&self) -> f64 {
        self.clock
    }
    pub(crate) fn next_wake(&self) -> Option<f64> {
        if self.stopped {
            return None;
        }
        let pending = self.pending.as_ref().map(|(due, _)| *due);
        let refresh = (self.active && self.tree_visible() && self.online)
            .then_some(self.due)
            .flatten();
        let copied = self.presentation.copied_until;
        [pending, refresh, self.reader.next_wake(), copied]
            .into_iter()
            .flatten()
            .reduce(f64::min)
    }
    pub fn poll(&mut self, now: f64) -> bool {
        self.clock = now;
        let mut changed = self.observe_document_write();
        if self.pending.as_ref().is_some_and(|(due, _)| now >= *due) {
            if let Some((_, changes)) = self.pending.take() {
                let mut reader_changed = changes.is_none();
                if let Some(changes) = changes {
                    for (directory, path) in changes {
                        reader_changed |= self.reader.target().is_some_and(|target| {
                            codenomad_client::same_server_path(&directory, &target.directory)
                        });
                        self.tree.invalidate(&directory, Some(&path));
                    }
                } else {
                    self.tree.invalidate_all();
                }
                self.last_passive = Some(now);
                self.due = Some(now + 0.1);
                if reader_changed {
                    self.reader.invalidate();
                }
            }
        }
        for _ in 0..8 {
            let Ok((read, result)) = self.incoming.try_recv() else {
                break;
            };
            let collation = &self.collation;
            changed |= self.tree.complete(read, result, |entries| match collation {
                Ok(collation) => collation.sort_files(entries),
                Err(error) => Err(error.clone()),
            });
        }
        if !self.incoming.is_empty() {
            (self.wake)();
        }
        if self.active
            && self.tree_visible()
            && self.online
            && self.due.is_some_and(|due| now >= due)
        {
            self.due = None;
            let requests = self.tree.take_refresh();
            changed |= !requests.is_empty();
            self.launch(requests);
        }
        if changed {
            self.snapshot();
            self.due.get_or_insert(now + 0.1);
        }
        if !self.session_preview
            && self
                .reader
                .target()
                .is_some_and(|target| target.directory != self.tree.directory())
        {
            self.close_reader();
            changed = true;
        }
        self.reader
            .activate(self.active && !self.document.writing());
        changed |= self.reader.poll(now);
        changed |= self.document.poll(&mut self.reader);
        changed |= self
            .presentation
            .sync(&self.reader, self.document.revision());
        if self
            .presentation
            .copied_until
            .is_some_and(|until| now >= until)
        {
            self.presentation.copied_until = None;
            changed = true;
        }
        if self.presentation.search.open {
            changed |= self
                .presentation
                .search
                .sync(&self.document.edit().text, self.document.revision());
        }
        let markdown = self.document_kind()
            == Some(super::presentation::Kind::Text(
                super::document::Format::Markdown,
            ));
        changed |= self.pictures.sync(
            markdown.then(|| (self.document.scope(), self.document.revision())),
            markdown && !self.presentation.source && self.active && self.online && !self.stopped,
            &self.backend.base,
            &self.document.edit().text,
        );
        changed
    }
    fn launch(&mut self, requests: Vec<Read>) {
        for read in requests {
            let (backend, reads, out, wake) = (
                self.backend.clone(),
                self.reads.clone(),
                self.out.clone(),
                self.wake.clone(),
            );
            platform::spawn(async move {
                if let Some(result) = read.fetch(&backend, &reads).await {
                    if out.send((read, result)).await.is_ok() {
                        wake();
                    }
                }
            });
        }
        self.snapshot();
    }
    fn snapshot(&mut self) {
        self.rows = self
            .tree
            .rows()
            .into_iter()
            .map(|row| Row {
                entry: row.entry.clone(),
                parent: row.parent.into(),
                depth: row.depth,
                expanded: row.expanded,
                pos_in_set: row.pos_in_set,
                set_size: row.set_size,
                busy: self.tree.busy(&row.entry.path),
            })
            .collect();
        if self.shell_managed {
            self.actions.retain_rows(&self.rows);
        }
        self.rows_version = self.rows_version.wrapping_add(1);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
