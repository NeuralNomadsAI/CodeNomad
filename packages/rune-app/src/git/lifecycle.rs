use super::{
    Backend, Changes, Collation, HashMap, History, Lane, Mode, Reads, Repository, Requests,
    ScrollBookmark, TextEdit, Ui, Wake, Worktree, diff, image_cache,
};

impl Ui {
    #[cfg(test)]
    pub(crate) fn clear_worktrees_dirty_for_test(&mut self) {
        self.requests.slot_mut(Lane::Worktrees).dirty = false;
        self.worktrees_fresh = false;
    }

    #[cfg(test)]
    pub(crate) fn worktrees_dirty_for_test(&self) -> bool {
        self.requests.slot(Lane::Worktrees).dirty
    }

    #[cfg(test)]
    pub(crate) fn worktrees_fresh_for_test(&self) -> bool {
        self.worktrees_fresh
    }

    pub(crate) fn new(backend: Backend, root: Option<String>, reads: Reads, wake: Wake) -> Self {
        Self {
            requests: Requests::new(backend.clone(), reads, wake.clone()),
            images: image_cache(wake),
            backend,
            root,
            inventory: None,
            inventory_revision: 0,
            worktrees_fresh: false,
            worktrees_fresh_inflight: false,
            choices_cache: std::cell::RefCell::new(None),
            slug: "root".into(),
            session_slug: "root".into(),
            workspace_preview: false,
            scope: std::rc::Rc::new(()),
            tree_epoch: 0,
            index_revision: 0,
            index_checked: None,
            picker: false,
            placement_picker: false,
            zones: [[0.0; 4]; 2],
            body_bounds: [0.0; 4],
            active: true,
            online: false,
            shown: false,
            panel_reads_deferred: false,
            stopped: false,
            clock: 0.0,
            passive_due: None,
            passive_started: None,
            last_passive: None,
            mode: Mode::Workspace,
            hide_whitespace: true,
            filter: TextEdit::new(""),
            history: History::default(),
            changes: Changes::default(),
            checkout_drafts: HashMap::new(),
            menu: Default::default(),
            open_menu: None,
            changes_scroll: ScrollBookmark::default(),
            history_scroll: ScrollBookmark::default(),
            detail_scroll: ScrollBookmark::default(),
            reader: diff::Reader::default(),
            preview: None,
            preview_revision: 0,
            reconcile_revision: None,
            pending_row_focus: None,
            pending_discard: None,
            mutation_message: None,
            mutation_notice: None,
            invalidated_files: false,
            init_sessions: None,
            collation: Collation::try_default().ok(),
        }
    }

    pub(crate) fn workspace_id(&self) -> &str {
        &self.backend.workspace
    }

    /// A new process of the same installation gives the folder a new ID and may listen
    /// elsewhere: the conversation on screen keeps its panel and commit message.
    pub(super) fn follow_server(&mut self, backend: &Backend) {
        if self.backend.session == backend.session
            && (self.backend.workspace != backend.workspace || self.backend.base != backend.base)
            && self.backend.same_server(backend)
        {
            self.backend.workspace.clone_from(&backend.workspace);
            self.backend.base.clone_from(&backend.base);
            // The connection may be the bound one, which `bind_placed` then has nothing to renew for.
            self.renew_requests(backend);
        }
    }

    fn renew_requests(&mut self, backend: &Backend) {
        self.requests.renew(backend.clone());
        // A new process has no inventory worth caching.
        self.dirty(&[Lane::Worktrees]);
        self.invalidate_index();
    }

    pub(crate) fn bind(&mut self, backend: &Backend) -> bool {
        self.bind_placed(backend, None)
    }

    pub(super) fn bind_placed(&mut self, backend: &Backend, placement: Option<&str>) -> bool {
        if self.backend.workspace != backend.workspace || self.backend.base != backend.base {
            return false;
        }
        let placement =
            placement.or_else(|| (self.backend.session != backend.session).then_some("root"));
        if !self.backend.client.same_connection(&backend.client) {
            let previous = self.backend.client.server_identity();
            if previous.is_none() || previous != backend.client.server_identity() {
                return false;
            }
            self.backend.client = backend.client.clone();
            self.backend.client_id.clone_from(&backend.client_id);
            self.renew_requests(backend);
        }
        let keep_checkout = self.backend.same_checkout(backend)
            && placement.is_none_or(|slug| self.session_slug == slug);
        if self.backend.session != backend.session
            || self.backend.session_directory != backend.session_directory
            || placement.is_some_and(|slug| self.session_slug != slug)
        {
            self.backend.session.clone_from(&backend.session);
            self.backend
                .session_directory
                .clone_from(&backend.session_directory);
            if let Some(slug) = placement {
                self.session_slug = slug.into();
            }
            self.close_preview();
            if !keep_checkout
                && self.slug != self.session_slug
                && self.changes.draft.text.is_empty()
            {
                let previous = self.tree().cloned();
                self.slug.clone_from(&self.session_slug);
                self.reset_tree(previous.as_ref());
            }
        }
        true
    }

    pub(crate) fn detach_session(&mut self) {
        self.backend.session.clear();
        self.backend.session_directory = None;
        self.session_slug = "root".into();
        self.placement_picker = false;
        self.pending_discard = None;
        self.close_preview();
    }

    pub(crate) fn online(&mut self, online: bool) {
        if self.online == online || self.stopped {
            return;
        }
        self.online = online;
        if online {
            self.invalidate_index();
            self.dirty(&[
                Lane::Worktrees,
                Lane::Changes,
                Lane::History,
                Lane::Preferences,
            ]);
            if self.has_local_preview() {
                self.dirty(&[Lane::Preview]);
            }
        } else {
            self.picker = false;
            self.pending_discard = None;
        }
        self.demand();
    }

    pub(crate) fn activate(&mut self, active: bool) {
        if !active {
            self.keep_scroll();
            self.placement_picker = false;
            self.pending_discard = None;
            self.init_sessions = None;
        } else if !self.active {
            self.invalidate_index();
            self.retry_panel_reads();
        }
        self.active = active;
        self.demand();
    }

    pub(crate) fn show(&mut self, shown: bool) {
        if self.shown != shown {
            if !shown {
                self.keep_scroll();
                self.picker = false;
                self.pending_discard = None;
            }
            self.shown = shown;
            if shown {
                self.retry_panel_reads();
            }
            if shown && self.mode == Mode::Changes && self.has_local_preview() {
                self.dirty(&[Lane::Changes, Lane::Preview]);
            }
            self.demand();
        }
    }

    pub(crate) fn mode(&self) -> Mode {
        self.mode
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.reader
            .retained_bytes()
            .saturating_add(self.history.retained_bytes())
    }

    pub(crate) fn draft_bytes(&self) -> usize {
        self.changes.draft.text.len()
            + self
                .checkout_drafts
                .values()
                .map(|(_, draft)| draft.len())
                .sum::<usize>()
    }

    pub(crate) fn evict_inactive_caches(&mut self) -> usize {
        let mut freed = self.reader.retained_bytes();
        if freed > 0 {
            self.reader.clear();
            if self.preview.is_some() {
                self.dirty(&[Lane::Preview]);
            }
        }
        let history_freed = self.history.evict_cached();
        if history_freed > 0 {
            self.dirty(&[Lane::History, Lane::Details]);
            freed = freed.saturating_add(history_freed);
        }
        freed
    }

    #[cfg(test)]
    pub(crate) fn fixture_load_diff(&mut self, path: &str, before: String, after: String) {
        let _ = self.reader.replace(
            codenomad_client::git::Diff::Text { before, after },
            path,
            false,
            &self.images,
        );
    }

    pub(crate) fn set_mode(&mut self, mode: Mode) {
        if self.mode != mode {
            self.keep_scroll();
            if mode != Mode::Changes {
                self.pending_discard = None;
            }
            self.mode = mode;
            self.retry_panel_reads();
            self.demand();
        }
    }

    fn keep_scroll(&self) {
        self.changes_scroll.retain_for_remount();
        self.history_scroll.retain_for_remount();
        self.detail_scroll.retain_for_remount();
    }

    pub(super) fn retry_panel_reads(&mut self) {
        let lanes: &[Lane] = match self.mode {
            Mode::Workspace => &[Lane::Worktrees],
            Mode::Changes => &[Lane::Worktrees, Lane::Changes, Lane::Preferences],
            Mode::History => &[Lane::Worktrees, Lane::History, Lane::Details],
        };
        for &lane in lanes {
            let slot = self.requests.slot_mut(lane);
            slot.dirty |= slot.error.is_some();
        }
    }

    pub(crate) fn tree(&self) -> Option<&Worktree> {
        self.inventory
            .as_ref()?
            .trees
            .iter()
            .find(|tree| tree.slug == self.slug && !tree.missing)
    }

    pub(crate) fn session_checkout_removed(&self) -> bool {
        self.session_slug != "root"
            && self.inventory.as_ref().is_some_and(|inventory| {
                !inventory.trees.is_empty()
                    && !inventory
                        .trees
                        .iter()
                        .any(|tree| tree.slug == self.session_slug)
            })
    }

    pub(super) fn select_tree(&mut self, slug: String) {
        if self.slug != slug
            && self.inventory.as_ref().is_some_and(|list| {
                list.trees
                    .iter()
                    .any(|tree| tree.slug == slug && !tree.missing)
            })
        {
            let previous = self.tree().cloned();
            self.slug = slug;
            self.reset_tree(previous.as_ref());
            self.demand();
        }
    }

    pub(super) fn reset_tree(&mut self, previous: Option<&Worktree>) {
        let previous_epoch = self.tree_epoch;
        self.tree_epoch = self.tree_epoch.wrapping_add(1);
        self.index_checked = None;
        self.scope = std::rc::Rc::new(());
        self.picker = false;
        let open = self.changes.open;
        if let Some(previous) = previous
            && !self.changes.draft.text.is_empty()
            && self.changes.amend_prefilled.as_deref() != Some(self.changes.draft.text.as_str())
        {
            self.checkout_drafts.insert(
                previous.directory.clone(),
                (previous_epoch, std::mem::take(&mut self.changes.draft.text)),
            );
        }
        self.changes = Changes::default();
        if let Some(directory) = self.tree().map(|tree| tree.directory.clone())
            && let Some((_, draft)) = self.checkout_drafts.remove(&directory)
        {
            self.changes.draft = TextEdit::new(draft);
        }
        self.menu = Default::default();
        self.open_menu = None;
        self.changes.open = open;
        self.changes_scroll = ScrollBookmark::default();
        self.history_scroll = ScrollBookmark::default();
        self.detail_scroll = ScrollBookmark::default();
        self.history = History::default();
        self.mutation_message = None;
        self.reconcile_revision = None;
        self.pending_row_focus = None;
        self.pending_discard = None;
        self.close_preview();
        for lane in [
            Lane::Changes,
            Lane::History,
            Lane::Details,
            Lane::AmendDetails,
        ] {
            *self.requests.slot_mut(lane) = Default::default();
        }
    }

    pub(super) fn repository(&self) -> Repository {
        self.inventory
            .as_ref()
            .map_or(Repository::Unknown, |inventory| inventory.repository)
    }

    pub(crate) fn set_hide_whitespace(&mut self, hide: bool) {
        if self.hide_whitespace == hide {
            return;
        }
        self.hide_whitespace = hide;
        self.changes.project(hide);
        self.requests.slot_mut(Lane::Changes).cancel();
        self.invalidate_index();
        if let Some(target) = &self.preview {
            self.reader.rebuild(&target.path, hide);
        }
        self.demand();
    }
}
