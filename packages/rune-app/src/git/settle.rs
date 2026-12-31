use super::*;
use codenomad_client::git::Status;

impl Ui {
    pub(crate) fn poll(&mut self, now: f64) -> bool {
        self.clock = now;
        if self.passive_due.is_some_and(|due| now >= due) {
            self.passive_due = None;
            self.passive_started = None;
            self.last_passive = Some(now);
            self.dirty(&[Lane::Changes, Lane::History]);
            if self
                .preview
                .as_ref()
                .is_some_and(|target| matches!(target.source, Source::Local(_)))
            {
                self.dirty(&[Lane::Preview]);
            }
        }
        let changed = self.reader.poll_images() | self.poll_results();
        let before = self.loading();
        self.demand();
        changed || before != self.loading()
    }

    pub(super) fn poll_results(&mut self) -> bool {
        let mut changed = false;
        while let Some(done) = self.requests.take() {
            changed = true;
            match done {
                Completed::Read(lane, Ok(value)) => self.accept(lane, value),
                Completed::Read(lane, Err(error)) => self.read_failed(lane, error),
                Completed::Mutation(completed) => {
                    let crate::git::request::CompletedMutation {
                        epoch,
                        tree,
                        source,
                        action,
                        outcome,
                    } = *completed;
                    self.settle_mutation(epoch, &tree, action, outcome);
                    if !self.backend.client.same_connection(&source.client) {
                        self.mutation_notice = None;
                    }
                }
            }
        }
        changed
    }

    pub(super) fn read_failed(&mut self, lane: Lane, error: Error) {
        if lane == Lane::Worktrees {
            if self.worktrees_fresh_inflight {
                self.worktrees_fresh = true;
            }
            self.worktrees_fresh_inflight = false;
        }
        if lane == Lane::Changes {
            self.index_checked = None;
        }
        self.requests.slot_mut(lane).error = Some(git_message(&error, ErrorContext::Read));
    }

    pub(super) fn accept(&mut self, lane: Lane, value: Value) {
        match value {
            Value::Preferences(hide) => self.set_hide_whitespace(hide),
            Value::InitSessions(sessions) => self.init_sessions = Some(sessions),
            Value::Worktrees(inventory) => {
                self.worktrees_fresh_inflight = false;
                let previous = self.tree().cloned();
                let repository = self.repository();
                let first = self.inventory.replace(inventory).is_none();
                self.inventory_revision = self.inventory_revision.wrapping_add(1);
                if self.session_checkout_removed() {
                    self.close_preview();
                }
                // Resolving the initial checkout keeps the live draft and its edit scope.
                if first && self.tree().is_some() {
                    return;
                }
                if self.tree().is_none() {
                    // The conversation's placement is not a request to browse the root.
                    self.slug.clone_from(&self.session_slug);
                }
                let replaced = previous
                    .as_ref()
                    .zip(self.tree())
                    .is_none_or(|(a, b)| !same_tree(a, b));
                if replaced || repository != self.repository() {
                    let notice = self.mutation_message.take();
                    self.reset_tree(previous.as_ref());
                    if !replaced {
                        self.mutation_message = notice;
                    }
                } else if previous
                    .as_ref()
                    .zip(self.tree())
                    .is_some_and(|(a, b)| a.branch != b.branch || a.head != b.head)
                {
                    self.invalidate_checkout_content();
                }
            }
            Value::TruncatedChanges(statuses) => {
                self.index_checked = None;
                self.pending_discard = None;
                self.display_changes(statuses, true);
            }
            Value::Changes(statuses, revision, index_revision) => {
                // Keep Changes readable while generated files keep arriving. An
                // older display snapshot grants neither a write nor reader adoption.
                let fresh = !self.requests.slot(lane).dirty && self.passive_due.is_none();
                self.display_changes(statuses, false);
                if self.pending_discard.is_some() && !self.pending_discard_matches_current() {
                    self.pending_discard = None;
                }
                self.index_checked = Some(index_revision);
                if fresh
                    && index_revision == self.index_revision
                    && revision.is_none_or(|revision| self.preview_revision == revision)
                {
                    self.reconcile_preview();
                }
            }
            Value::History(mut page, more) => {
                // Continuation pages echo their pinned cursor, not the live HEAD.
                if !more && self.tree().is_some_and(|tree| page.head != tree.head) {
                    self.invalidate_index();
                    self.dirty(&[Lane::Worktrees]);
                }
                if let Some(previous) = &self.history.page {
                    if more {
                        let existing: HashSet<_> =
                            previous.commits.iter().map(|commit| &commit.id).collect();
                        if page.head != previous.head
                            || page
                                .commits
                                .iter()
                                .any(|commit| existing.contains(&commit.id))
                        {
                            self.requests.slot_mut(lane).error =
                                Some(GitMessage::Key("settings.info.actions.failed"));
                            return;
                        }
                        page.commits.splice(..0, previous.commits.iter().cloned());
                    } else if page.head == previous.head
                        && page.commits.len() < previous.commits.len()
                        && page
                            .commits
                            .iter()
                            .zip(&previous.commits)
                            .all(|(a, b)| a.id == b.id)
                    {
                        page.commits
                            .extend_from_slice(&previous.commits[page.commits.len()..]);
                        page.has_more = previous.has_more;
                    }
                }
                self.history.page = Some(page);
                *self.history.dates.get_mut() = None;
                if !more {
                    self.prefill_amend_draft();
                }
            }
            Value::Details(details) => {
                self.history.details = Some(details);
                self.prefill_amend_draft();
            }
            Value::AmendDetails(details) => {
                if self.head_commit_id() == Some(details.id.as_str()) {
                    self.changes.amend_head_message = Some((details.id, details.message));
                    self.prefill_amend_draft();
                }
            }
            Value::Preview(content) => {
                if let Some(target) = &self.preview
                    && self
                        .reader
                        .replace(content, &target.path, self.hide_whitespace, &self.images)
                        .is_err()
                {
                    self.requests.slot_mut(lane).error =
                        Some(GitMessage::Key("toolCall.output.tooLarge"));
                }
            }
        }
    }

    fn display_changes(&mut self, mut statuses: Vec<Status>, truncated: bool) {
        if let Some(collation) = &self.collation {
            statuses.sort_by(|a, b| {
                collation
                    .compare(&a.path, &b.path)
                    .unwrap_or_else(|_| a.path.cmp(&b.path))
            });
        }
        self.changes.truncated = truncated;
        self.changes.replace(statuses, self.hide_whitespace);
    }

    pub(super) fn settle_mutation(
        &mut self,
        epoch: u64,
        origin: &Worktree,
        action: Mutation,
        outcome: codenomad_client::history::Result<()>,
    ) {
        if self.stopped {
            return;
        }
        let init = matches!(&action, Mutation::Init(_));
        let commit_mutation = matches!(
            &action,
            Mutation::Commit { .. } | Mutation::CommitAmend { .. }
        );
        if init {
            self.dirty(&[Lane::Worktrees, Lane::InitSessions]);
        } else if commit_mutation && outcome.is_ok() {
            self.dirty(&[Lane::Worktrees]);
        }
        self.invalidate_index();
        self.dirty(&[Lane::History]);
        self.invalidated_files = true;
        if epoch != self.tree_epoch || !self.tree().is_some_and(|tree| same_tree(origin, tree)) {
            if outcome.is_ok()
                && let Mutation::Commit { draft, .. } | Mutation::CommitAmend { draft, .. } =
                    &action
                && self
                    .checkout_drafts
                    .get(&origin.directory)
                    .is_some_and(|(saved_epoch, saved)| *saved_epoch == epoch && saved == draft)
            {
                self.checkout_drafts.remove(&origin.directory);
            }
            return;
        }
        if self
            .preview
            .as_ref()
            .is_some_and(|target| matches!(target.source, Source::Local(_)))
        {
            self.dirty(&[Lane::Preview]);
        }
        let announce = matches!(
            &action,
            Mutation::Init(_) | Mutation::Commit { .. } | Mutation::CommitAmend { .. }
        );
        self.mutation_message = match (action, outcome) {
            (Mutation::Init(_), Ok(())) => {
                Some((true, GitMessage::Key("filesPanel.gitInit.success")))
            }
            (Mutation::Commit { draft, .. }, Ok(())) => {
                if self.changes.draft.text == draft {
                    self.changes.draft = TextEdit::new("");
                }
                self.changes.amend_prefilled = None;
                self.changes.amend_head_message = None;
                *self.requests.slot_mut(Lane::AmendDetails) = Default::default();
                Some((
                    true,
                    GitMessage::Key("instanceShell.gitChanges.commit.success"),
                ))
            }
            (Mutation::CommitAmend { draft, .. }, Ok(())) => {
                if self.changes.draft.text == draft {
                    self.changes.draft = TextEdit::new("");
                }
                self.changes.amend = false;
                self.changes.amend_prefilled = None;
                self.changes.amend_head_message = None;
                *self.requests.slot_mut(Lane::AmendDetails) = Default::default();
                Some((
                    true,
                    GitMessage::Key("instanceShell.gitChanges.commit.success"),
                ))
            }
            (Mutation::Paths(_, _, revision), Ok(())) => {
                self.changes.finish_bulk(revision);
                None
            }
            (
                Mutation::Discard {
                    selection_revision, ..
                },
                Ok(()),
            ) => {
                self.changes.finish_bulk(selection_revision);
                None
            }
            (Mutation::Init(_), Err(error)) => {
                Some((false, git_message(&error, ErrorContext::Init)))
            }
            (Mutation::Commit { .. }, Err(error)) => {
                if head_conflict(&error) {
                    self.dirty(&[Lane::Worktrees]);
                }
                Some((false, git_message(&error, ErrorContext::Commit)))
            }
            (Mutation::CommitAmend { .. }, Err(error)) => {
                if head_conflict(&error) {
                    self.dirty(&[Lane::Worktrees]);
                    self.changes.amend_prefilled = None;
                }
                Some((false, git_message(&error, ErrorContext::Amend)))
            }
            (Mutation::Paths(..), Err(error)) => {
                if head_conflict(&error) {
                    self.dirty(&[Lane::Worktrees]);
                    self.changes.amend_prefilled = None;
                }
                Some((false, git_message(&error, ErrorContext::StageOrUnstage)))
            }
            (Mutation::Discard { .. }, Err(error)) => {
                Some((false, git_message(&error, ErrorContext::Discard)))
            }
        };
        if announce {
            self.mutation_notice = self.mutation_message.clone();
        }
    }

    pub(crate) fn take_files_invalidation(&mut self) -> bool {
        std::mem::take(&mut self.invalidated_files)
    }

    pub(super) fn loading(&self) -> bool {
        (self.inventory.is_none() && self.requests.slot(Lane::Worktrees).busy())
            || match self.mode {
                Mode::Workspace => false,
                Mode::Changes => self.requests.slot(Lane::Changes).busy(),
                Mode::History => {
                    self.requests.slot(Lane::History).busy()
                        || self.requests.slot(Lane::Details).busy()
                }
            }
    }
}

fn same_tree(a: &Worktree, b: &Worktree) -> bool {
    a.slug == b.slug
        && same_server_path(&a.directory, &b.directory)
        && match (&a.service_directory, &b.service_directory) {
            (None, None) => true,
            (Some(a), Some(b)) => same_server_path(a, b),
            _ => false,
        }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ErrorContext {
    Read,
    StageOrUnstage,
    Discard,
    Commit,
    Amend,
    Init,
}

fn head_conflict(error: &Error) -> bool {
    error
        .downcast_ref::<Refusal>()
        .and_then(|refusal| refusal.code.as_deref())
        == Some("git_head_changed")
}

fn git_message(error: &Error, context: ErrorContext) -> GitMessage {
    if head_conflict(error) {
        return GitMessage::Key("gitPanel.error.worktreeChanged");
    }
    let fallback = match context {
        ErrorContext::Commit | ErrorContext::Amend => "instanceShell.gitChanges.commit.error",
        ErrorContext::Read
        | ErrorContext::StageOrUnstage
        | ErrorContext::Discard
        | ErrorContext::Init => "rune.failed",
    };
    if context == ErrorContext::Init {
        if let Some(refusal) = error.downcast_ref::<Refusal>() {
            let key = match refusal.code.as_deref() {
                Some("git_init_unsupported") => Some("filesPanel.gitInit.unsupported"),
                Some("git_init_repository_exists") => Some("filesPanel.gitInit.exists"),
                Some("git_init_directory_mismatch") => Some("filesPanel.gitInit.mismatch"),
                Some("git_required") => Some("filesPanel.gitInit.gitRequired"),
                _ if matches!(refusal.status, 403 | 404) => Some("filesPanel.gitInit.notOwned"),
                _ if refusal.status == 409 => Some("filesPanel.gitInit.deleting"),
                _ => None,
            };
            if let Some(key) = key {
                return GitMessage::Key(key);
            }
            return match refusal.message() {
                Some(detail) => GitMessage::InitErrorRaw(detail.to_owned()),
                None => GitMessage::InitErrorKey(fallback),
            };
        }
        return GitMessage::InitErrorKey(git_error_key(error).unwrap_or(fallback));
    }

    if let Some(refusal) = error.downcast_ref::<Refusal>() {
        if refusal.code.as_deref() == Some("git_required") {
            return GitMessage::Key("filesPanel.gitInit.gitRequired");
        }
        if matches!(context, ErrorContext::Discard | ErrorContext::Amend) && refusal.status == 404 {
            if let Some(message) = refusal.message()
                && !is_generic_route_not_found(message)
            {
                return GitMessage::Raw(message.to_owned());
            }
            return GitMessage::Key("integrations.line.unsupported");
        }
        if let Some(message) = refusal.message() {
            return GitMessage::Raw(message.to_owned());
        }
        return GitMessage::Key(fallback);
    }

    GitMessage::Key(git_error_key(error).unwrap_or(fallback))
}

fn is_generic_route_not_found(message: &str) -> bool {
    let trimmed = message.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("not found")
        || trimmed.eq_ignore_ascii_case("route not found")
        || (trimmed.len() >= 12 && trimmed.as_bytes()[..12].eq_ignore_ascii_case(b"cannot post "))
        || (trimmed.len() >= 6 && trimmed.as_bytes()[..6].eq_ignore_ascii_case(b"route "))
}

fn git_error_key(error: &Error) -> Option<&'static str> {
    let git_error = error.downcast_ref::<GitError>()?;
    match git_error {
        GitError::CheckoutUnavailable => Some("gitPanel.error.checkoutUnavailable"),
        GitError::UnconfirmedMutation => Some("gitPanel.error.unconfirmedMutation"),
        GitError::OversizedContent => Some("toolCall.output.tooLarge"),
        GitError::UnsupportedImageType => Some("filesPanel.binary"),
        GitError::InvalidRequest | GitError::UnexpectedResponse => {
            Some("settings.info.actions.failed")
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod cross_lot_f02_tests;

#[cfg(test)]
mod route_not_found_tests {
    use super::is_generic_route_not_found;

    #[test]
    fn recognizes_generic_route_not_found_without_allocating() {
        for message in [
            "",
            "   \t\n ",
            "NOT FOUND",
            " Route Not Found ",
            "CANNOT POST /api/x",
            "Route /x",
        ] {
            assert!(is_generic_route_not_found(message), "{message:?}");
        }
        for message in ["route", "cannot post", "éééééééééééé", "merge conflict"] {
            assert!(!is_generic_route_not_found(message), "{message:?}");
        }
    }
}
