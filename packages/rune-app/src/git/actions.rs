use super::{Lane, Mode, Mutation, PendingDiscard, Ui, changes::Id};
use codenomad_client::{
    git::{Repository, Section},
    same_server_path,
};
use rune::edit::TextEdit;
use std::collections::HashSet;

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
        self.can_read_panel()
            && self.requests.mutation.is_none()
            && self.tree().is_some()
            // The catalogue-only connection does not fence index mutations.
            && !self.backend.session.is_empty()
            && self.mode == Mode::Changes
            && self.repository() == Repository::Git
            && self.changes.ready()
    }

    pub(super) fn head_commit_id(&self) -> Option<&str> {
        if let Some(head) = self
            .tree()
            .and_then(|tree| tree.head.as_deref())
            .map(str::trim)
            .filter(|head| !head.is_empty())
        {
            return Some(head);
        }
        if !self.requests.slot(Lane::History).dirty
            && let Some(page) = &self.history.page
            && let Some(commit) = page.commits.first()
        {
            return Some(commit.id.as_str());
        }
        None
    }

    pub(super) fn has_head_commit(&self) -> bool {
        self.head_commit_id().is_some()
    }

    pub(super) fn amend_target(&self) -> Option<(&str, Option<&str>)> {
        Some((self.head_commit_id()?, self.tree()?.branch.as_deref()))
    }

    pub(super) fn can_amend(&self) -> bool {
        self.can_change_index() && self.has_head_commit()
    }

    pub(super) fn history_matches_head(&self) -> bool {
        let Some(page) = &self.history.page else {
            return false;
        };
        if self.requests.slot(Lane::History).dirty {
            return false;
        }
        match self
            .tree()
            .and_then(|tree| tree.head.as_deref())
            .map(str::trim)
            .filter(|head| !head.is_empty())
        {
            Some(head) => page.head.as_deref() == Some(head),
            None => true,
        }
    }

    pub(super) fn amend_details_matches_head(&self) -> bool {
        let Some(head) = self.head_commit_id() else {
            return false;
        };
        self.changes
            .amend_head_message
            .as_ref()
            .is_some_and(|(id, message)| id == head && !message.trim().is_empty())
            || self
                .history
                .details
                .as_ref()
                .is_some_and(|details| details.id == head && !details.message.trim().is_empty())
    }

    pub(super) fn amend_draft_can_prefill(&self) -> bool {
        self.changes.amend
            && (self.changes.draft.text.trim().is_empty()
                || self.changes.amend_prefilled.as_deref()
                    == Some(self.changes.draft.text.as_str()))
    }

    pub(super) fn latest_commit_message(&self) -> Option<&str> {
        let head = self.head_commit_id()?;
        if let Some((id, message)) = &self.changes.amend_head_message
            && id == head
            && !message.trim().is_empty()
        {
            return Some(message.trim());
        }
        if let Some(details) = &self.history.details
            && details.id == head
            && !details.message.trim().is_empty()
        {
            return Some(details.message.trim());
        }
        if self.history_matches_head()
            && let Some(commit) = self
                .history
                .page
                .as_ref()
                .and_then(|page| page.commits.first())
            && commit.id == head
        {
            let subject = commit.subject.trim();
            if !subject.is_empty() {
                return Some(subject);
            }
        }
        None
    }

    pub(super) fn prefill_amend_draft(&mut self) {
        if self.amend_draft_can_prefill()
            && let Some(message) = self.latest_commit_message().map(str::to_owned)
            && self.changes.draft.text != message
        {
            self.changes.draft = TextEdit::new(message.clone());
            self.changes.amend_prefilled = Some(message);
        }
    }

    pub(super) fn toggle_amend(&mut self) {
        if self.changes.amend {
            self.changes.amend = false;
            if self.changes.amend_prefilled.as_deref() == Some(self.changes.draft.text.as_str()) {
                self.changes.draft = TextEdit::new("");
            }
            self.changes.amend_prefilled = None;
            return;
        }
        if !self.can_amend() {
            return;
        }
        self.changes.amend = true;
        self.mutation_message = None;
        if self.changes.draft.text.trim().is_empty() {
            self.prefill_amend_draft();
            if !self.amend_details_matches_head() {
                self.dirty(&[Lane::AmendDetails]);
                self.demand();
            }
        }
    }

    fn mutation(&mut self, action: Mutation) {
        let allowed = match &action {
            Mutation::Paths(..) | Mutation::Discard { .. } => {
                self.can_read_panel() && self.requests.mutation.is_none() && self.tree().is_some()
            }
            Mutation::Commit { .. } | Mutation::CommitAmend { .. } | Mutation::Init(_) => {
                self.can_mutate()
            }
        };
        if allowed && let Some(tree) = self.tree().cloned() {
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

    fn discard_warnings(
        &self,
        section: Section,
        target_rows: &[&super::changes::Row],
        paths: &[String],
    ) -> (HashSet<String>, HashSet<String>) {
        let deleted: HashSet<String> = target_rows
            .iter()
            .filter(|row| match row.id.section {
                Section::Unstaged => row.change.kind == "untracked",
                Section::Staged => matches!(
                    row.change.kind.as_str(),
                    "added" | "renamed" | "copied" | "untracked"
                ),
            })
            .map(|row| row.id.path.clone())
            .collect();
        let also_unstaged: HashSet<String> = if section == Section::Staged {
            let unstaged = self.changes.unstaged_paths();
            paths
                .iter()
                .filter(|path| unstaged.contains(path.as_str()))
                .cloned()
                .collect()
        } else {
            HashSet::new()
        };
        (also_unstaged, deleted)
    }

    pub(super) fn request_discard(&mut self, id: &Id, focus: Option<&str>) {
        if !self.can_change_index() {
            return;
        }
        let target_rows = self.changes.target_rows(id);
        let paths = self.changes.paths(id);
        if target_rows.is_empty() || paths.is_empty() {
            return;
        }
        let row_ids: Vec<Id> = target_rows.iter().map(|row| row.id.clone()).collect();
        let (also_unstaged, deleted) = self.discard_warnings(id.section, &target_rows, &paths);
        self.pending_discard = Some(PendingDiscard {
            epoch: self.tree_epoch,
            section: id.section,
            row_ids,
            paths,
            also_unstaged,
            deleted,
            selection_revision: self.changes.selection_revision,
            focus_order: self.changes.focus_order(focus),
        });
    }

    pub(super) fn pending_discard_matches_current(&self) -> bool {
        let Some(pending) = &self.pending_discard else {
            return false;
        };
        if pending.paths.is_empty() || pending.row_ids.is_empty() {
            return false;
        }
        let mut current_rows = Vec::with_capacity(pending.row_ids.len());
        let mut current_paths = Vec::with_capacity(pending.paths.len());
        let mut seen = HashSet::new();
        for id in &pending.row_ids {
            let Some(row) = self.changes.find(id) else {
                return false;
            };
            if let Some(old) = &row.original_path
                && row.change.kind == "renamed"
                && seen.insert(old.as_str())
            {
                current_paths.push(old.clone());
            }
            if seen.insert(row.id.path.as_str()) {
                current_paths.push(row.id.path.clone());
            }
            current_rows.push(row);
        }
        let (also_unstaged, deleted) =
            self.discard_warnings(pending.section, &current_rows, &current_paths);
        current_paths == pending.paths
            && also_unstaged == pending.also_unstaged
            && deleted == pending.deleted
    }

    pub(super) fn pending_discard_valid(&self) -> bool {
        let Some(pending) = &self.pending_discard else {
            return false;
        };
        pending.epoch == self.tree_epoch
            && self.can_change_index()
            && self.index_checked == Some(self.index_revision)
            && self.pending_discard_matches_current()
    }

    pub(super) fn cancel_discard(&mut self) {
        self.pending_discard = None;
    }

    pub(super) fn confirm_discard(&mut self) {
        if !self.pending_discard_valid() {
            return;
        }
        let Some(pending) = self.pending_discard.take() else {
            return;
        };
        self.pending_row_focus = pending.focus_order;
        self.mutation(Mutation::Discard {
            section: pending.section,
            paths: pending.paths,
            also_unstaged: pending.also_unstaged.into_iter().collect(),
            selection_revision: pending.selection_revision,
        });
    }

    pub(crate) fn can_commit(&self) -> bool {
        let changes = self.requests.slot(Lane::Changes);
        let preference = self.requests.slot(Lane::Preferences);
        let ready_target = if self.changes.amend {
            self.has_head_commit()
        } else {
            self.changes.section(Section::Staged).next().is_some()
        };
        self.can_mutate()
            && self.can_change_index()
            && self.index_checked == Some(self.index_revision)
            && changes.error.is_none()
            && !preference.busy()
            && !preference.dirty
            && preference.error.is_none()
            && self.passive_due.is_none()
            && !changes.dirty
            && !changes.busy()
            && ready_target
            && !self.changes.draft.text.trim().is_empty()
    }

    pub(super) fn commit(&mut self, displayed_amend: Option<(&str, Option<&str>)>) {
        let current_amend = self.changes.amend.then(|| self.amend_target()).flatten();
        if displayed_amend != current_amend {
            return;
        }
        if self.can_commit() {
            let draft = self.changes.draft.text.clone();
            let message = draft.trim().to_owned();
            if let Some((head, branch)) = displayed_amend {
                self.mutation(Mutation::CommitAmend {
                    head: head.to_owned(),
                    reference: branch
                        .map_or_else(|| "HEAD".into(), |branch| format!("refs/heads/{branch}")),
                    message,
                    draft,
                });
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
