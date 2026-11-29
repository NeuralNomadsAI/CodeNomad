use super::{Lane, Mode, Mutation, PendingDiscard, Ui, changes::Id};
use codenomad_client::{
    git::{Repository, Section},
    same_server_path,
};
use rune::edit::TextEdit;

impl Ui {
    pub(super) fn can_read_panel(&self) -> bool {
        self.active && self.online && self.shown && !self.stopped
    }

    pub(super) fn can_mutate(&self) -> bool {
        let worktrees = self.requests.slot(Lane::Worktrees);
        self.can_read_panel()
            && self.requests.mutation.is_none()
            && self.tree().is_some()
            && !worktrees.busy()
            && !worktrees.dirty
            && worktrees.error.is_none()
    }

    pub(super) fn can_change_index(&self) -> bool {
        let changes = self.requests.slot(Lane::Changes);
        let preference = self.requests.slot(Lane::Preferences);
        self.can_mutate()
            // The catalogue-only connection does not fence index mutations.
            && !self.backend.session.is_empty()
            && self.mode == Mode::Changes
            && self.repository() == Repository::Git
            && self.changes.ready()
            && self.index_checked == Some(self.index_revision)
            && changes.error.is_none()
            && !preference.busy()
            && !preference.dirty
            && preference.error.is_none()
    }

    pub(super) fn has_head_commit(&self) -> bool {
        self.tree()
            .and_then(|tree| tree.head.as_deref())
            .is_some_and(|head| !head.trim().is_empty())
            || self
                .history
                .page
                .as_ref()
                .is_some_and(|page| !page.commits.is_empty())
    }

    pub(super) fn can_amend(&self) -> bool {
        self.can_change_index() && self.has_head_commit()
    }

    pub(super) fn latest_commit_message(&self) -> Option<&str> {
        let page = self.history.page.as_ref()?;
        let commit = page.commits.first()?;
        if let Some(details) = &self.history.details
            && details.id == commit.id
            && !details.message.trim().is_empty()
        {
            return Some(details.message.trim());
        }
        let subject = commit.subject.trim();
        (!subject.is_empty()).then_some(subject)
    }

    pub(super) fn prefill_amend_draft(&mut self) {
        if self.changes.amend
            && self.changes.draft.text.trim().is_empty()
            && let Some(message) = self.latest_commit_message().map(str::to_owned)
        {
            self.changes.draft = TextEdit::new(message);
        }
    }

    pub(super) fn toggle_amend(&mut self) {
        if self.changes.amend {
            self.changes.amend = false;
            return;
        }
        if !self.can_amend() {
            return;
        }
        self.changes.amend = true;
        self.mutation_message = None;
        if self.changes.draft.text.trim().is_empty() {
            if self.latest_commit_message().is_some() {
                self.prefill_amend_draft();
            } else {
                self.dirty(&[Lane::History]);
                self.demand();
            }
        }
    }

    fn mutation(&mut self, action: Mutation) {
        if self.can_mutate()
            && let Some(tree) = self.tree().cloned()
        {
            for lane in [Lane::Changes, Lane::History, Lane::Preview] {
                self.requests.slot_mut(lane).cancel();
            }
            self.mutation_message = None;
            self.reconcile_revision = Some(self.preview_revision);
            self.requests.mutate(self.tree_epoch, tree, action);
        }
    }

    pub(super) fn move_paths(&mut self, id: &Id, focus: Option<&str>) {
        let paths = self.changes.paths(id);
        if self.can_change_index() && !paths.is_empty() {
            self.pending_row_focus = self.changes.focus_order(focus);
            self.mutation(Mutation::Paths(
                id.section,
                paths,
                self.changes.selection_revision,
            ));
        }
    }

    pub(super) fn request_discard(&mut self, id: &Id, focus: Option<&str>) {
        let paths = self.changes.paths(id);
        if self.can_change_index() && !paths.is_empty() {
            self.pending_discard = Some(PendingDiscard {
                epoch: self.tree_epoch,
                section: id.section,
                paths,
                selection_revision: self.changes.selection_revision,
                focus_order: self.changes.focus_order(focus),
            });
        }
    }

    pub(super) fn cancel_discard(&mut self) {
        self.pending_discard = None;
    }

    pub(super) fn confirm_discard(&mut self) {
        let Some(pending) = self.pending_discard.take() else {
            return;
        };
        if pending.epoch != self.tree_epoch || !self.can_change_index() || pending.paths.is_empty()
        {
            return;
        }
        self.pending_row_focus = pending.focus_order;
        self.mutation(Mutation::Discard {
            section: pending.section,
            paths: pending.paths,
            selection_revision: pending.selection_revision,
        });
    }

    pub(super) fn can_commit(&self) -> bool {
        let changes = self.requests.slot(Lane::Changes);
        let ready_target = if self.changes.amend {
            self.has_head_commit()
        } else {
            self.changes.section(Section::Staged).next().is_some()
        };
        self.can_change_index()
            && self.passive_due.is_none()
            && !changes.dirty
            && !changes.busy()
            && ready_target
            && !self.changes.draft.text.trim().is_empty()
    }

    pub(super) fn commit(&mut self) {
        if self.can_commit() {
            let draft = self.changes.draft.text.clone();
            let message = draft.trim().to_owned();
            if self.changes.amend {
                self.mutation(Mutation::CommitAmend { message, draft });
            } else {
                self.mutation(Mutation::Commit { message, draft });
            }
        }
    }

    pub(super) fn initialize(&mut self) {
        if self.mode != Mode::Workspace
            && self.repository() == Repository::Uninitialized
            && let Some(root) = &self.root
            && self
                .tree()
                .is_some_and(|tree| tree.slug == "root" && same_server_path(&tree.directory, root))
        {
            self.mutation(Mutation::Init(root.clone()));
        }
    }
}
