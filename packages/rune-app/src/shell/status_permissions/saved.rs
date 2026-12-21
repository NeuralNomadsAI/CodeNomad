use crate::{State, backend::Backend, platform, screen, strings};
use codenomad_client::{
    Receiver, Sender, TryRecvError,
    agent_api::{SavedPermission, SavedPermissions, SavedPermissionsError},
    bounded,
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space, catalogue, feedback,
    layout::{self, Layout},
    status_panel,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SavedFailure {
    Unavailable,
    WorkspaceUnavailable,
    Unauthorized,
    Forbidden,
    TooLarge,
    Error,
}

impl SavedFailure {
    pub(super) fn from_error(err: &codenomad_client::history::Error) -> Self {
        match err.downcast_ref::<SavedPermissionsError>() {
            Some(SavedPermissionsError::Unavailable) => Self::Unavailable,
            Some(SavedPermissionsError::WorkspaceUnavailable) => Self::WorkspaceUnavailable,
            Some(SavedPermissionsError::Unauthorized) => Self::Unauthorized,
            Some(SavedPermissionsError::Forbidden(_)) => Self::Forbidden,
            Some(SavedPermissionsError::TooLarge) => Self::TooLarge,
            Some(
                SavedPermissionsError::InvalidRequest(_)
                | SavedPermissionsError::TemporaryUnavailable(_)
                | SavedPermissionsError::UnexpectedResponse
                | SavedPermissionsError::Transport(_),
            )
            | None => Self::Error,
        }
    }

    pub(super) fn message_key(self) -> &'static str {
        match self {
            Self::Unavailable => "permissions.saved.unavailable",
            Self::WorkspaceUnavailable => "permissions.saved.workspaceUnavailable",
            Self::Unauthorized => "permissions.saved.unauthorized",
            Self::Forbidden => "permissions.saved.forbidden",
            Self::TooLarge => "permissions.saved.tooLarge",
            Self::Error => "permissions.saved.error",
        }
    }
}

#[derive(Clone)]
pub(super) struct SavedTarget {
    pub(super) backend: Backend,
    pub(super) directory: Option<String>,
    pub(super) online: bool,
}

pub(super) enum SavedTargetState {
    None,
    Pending,
    Ready(SavedTarget),
}

type SavedReply = (u64, Result<SavedPermissions, SavedFailure>);

struct SavedReadFlight {
    id: u64,
    backend: Backend,
    directory: Option<String>,
    _cancel: Sender<()>,
    reply: Receiver<SavedReply>,
}

#[derive(Default)]
pub(super) struct SavedRules {
    pub(super) open: bool,
    pub(super) dirty: bool,
    pub(super) visible: bool,
    bound_backend: Option<Backend>,
    target_directory: Option<String>,
    next_request_id: u64,
    read: Option<SavedReadFlight>,
    pub(super) snapshot: Option<SavedPermissions>,
    pub(super) version: u64,
    pub(super) failure: Option<SavedFailure>,
}

impl SavedRules {
    pub(super) fn loading(&self) -> bool {
        self.read.is_some()
    }

    pub(super) fn item(&self, index: usize) -> Option<&SavedPermission> {
        self.snapshot.as_ref()?.items.get(index)
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(super) fn error_key(&self) -> Option<&'static str> {
        self.failure.map(SavedFailure::message_key)
    }

    pub(super) fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.failure = None;
            self.dirty = true;
        } else {
            self.cancel_read();
            self.snapshot = None;
            self.failure = None;
            self.dirty = false;
            self.version = self.version.wrapping_add(1);
        }
    }

    pub(super) fn retry(&mut self) {
        if !self.open {
            return;
        }
        self.cancel_read();
        self.failure = None;
        self.dirty = true;
    }

    pub(super) fn cancel_read(&mut self) {
        self.read = None;
    }

    pub(super) fn reset_for_workspace(&mut self, workspace_id: &str) {
        let matches = self
            .bound_backend
            .as_ref()
            .is_some_and(|backend| backend.workspace == workspace_id)
            || self
                .read
                .as_ref()
                .is_some_and(|flight| flight.backend.workspace == workspace_id);
        if matches {
            *self = Self::default();
        }
    }

    fn same_backend_and_dir(
        prev: &Backend,
        prev_dir: Option<&str>,
        next: &Backend,
        next_dir: Option<&str>,
    ) -> bool {
        prev.base == next.base
            && prev.workspace == next.workspace
            && prev.client.same_connection(&next.client)
            && prev_dir == next_dir
    }

    fn same_target(&self, next: &SavedTarget) -> bool {
        self.bound_backend.as_ref().is_some_and(|prev| {
            Self::same_backend_and_dir(
                prev,
                self.target_directory.as_deref(),
                &next.backend,
                next.directory.as_deref(),
            )
        })
    }

    fn clear_for_target_change(&mut self) {
        self.read = None;
        self.snapshot = None;
        self.failure = None;
        self.bound_backend = None;
        self.target_directory = None;
        self.version = self.version.wrapping_add(1);
    }

    fn alloc_request_id(&mut self) -> u64 {
        self.next_request_id = self.next_request_id.wrapping_add(1);
        if self.next_request_id == 0 {
            self.next_request_id = 1;
        }
        self.next_request_id
    }

    #[cfg(test)]
    pub(super) fn inject_reply_for_test(
        &mut self,
        flight_id: u64,
        reply_id: u64,
        backend: Backend,
        directory: Option<String>,
        outcome: Result<SavedPermissions, SavedFailure>,
    ) {
        let (cancel, _cancelled) = bounded(1);
        let (out, reply) = bounded(1);
        let _ = out.try_send((reply_id, outcome));
        self.read = Some(SavedReadFlight {
            id: flight_id,
            backend,
            directory,
            _cancel: cancel,
            reply,
        });
    }

    pub(super) fn sync_and_poll(
        &mut self,
        visible: bool,
        target: SavedTargetState,
        reads: &platform::reads::Reads,
        wake: &rune::Waker,
    ) -> bool {
        let mut changed = false;
        if self.visible != visible {
            self.visible = visible;
            if !visible {
                if self.read.take().is_some() {
                    if self.open {
                        self.dirty = true;
                    }
                    changed = true;
                }
            } else if self.open && self.snapshot.is_none() && self.failure.is_none() {
                self.dirty = true;
            }
        }

        let active_target = match target {
            SavedTargetState::None => {
                if self.bound_backend.is_some()
                    || self.read.is_some()
                    || self.snapshot.is_some()
                    || self.failure.is_some()
                {
                    self.clear_for_target_change();
                    self.open = false;
                    self.dirty = false;
                    changed = true;
                }
                return changed;
            }
            SavedTargetState::Pending => {
                if self.bound_backend.is_some()
                    || self.read.is_some()
                    || self.snapshot.is_some()
                    || self.failure.is_some()
                {
                    self.clear_for_target_change();
                    changed = true;
                }
                if self.open {
                    self.dirty = true;
                }
                return changed;
            }
            SavedTargetState::Ready(target) => {
                if !self.same_target(&target) {
                    self.clear_for_target_change();
                    self.bound_backend = Some(target.backend.clone());
                    self.target_directory = target.directory.clone();
                    if self.open {
                        self.dirty = true;
                    }
                    changed = true;
                }
                target
            }
        };

        if let Some(flight) = &self.read {
            let received = match flight.reply.try_recv() {
                Ok(reply) => Some(Ok(reply)),
                Err(TryRecvError::Closed) => Some(Err(())),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(received) = received {
                let flight = self.read.take().expect("in-flight saved permissions read");
                let same_target = Self::same_backend_and_dir(
                    &flight.backend,
                    flight.directory.as_deref(),
                    &active_target.backend,
                    active_target.directory.as_deref(),
                );
                if same_target && self.visible && self.open {
                    match received {
                        Ok((reply_id, outcome)) if reply_id == flight.id => {
                            match outcome {
                                Ok(snapshot) => {
                                    self.snapshot = Some(snapshot);
                                    self.failure = None;
                                }
                                Err(failure) => {
                                    self.snapshot = None;
                                    self.failure = Some(failure);
                                }
                            }
                            self.version = self.version.wrapping_add(1);
                        }
                        Ok(_) => {
                            // Late or mismatched response id: discard without touching state.
                        }
                        Err(()) => {
                            self.snapshot = None;
                            self.failure = Some(SavedFailure::Error);
                            self.version = self.version.wrapping_add(1);
                        }
                    }
                }
                changed = true;
            }
        }

        if !active_target.online {
            if self.read.take().is_some() {
                changed = true;
            }
            return changed;
        }

        if self.visible && self.open && self.dirty && self.read.is_none() {
            let request_id = self.alloc_request_id();
            let (cancel, cancelled) = bounded(1);
            let (out, reply) = bounded(1);
            let backend = active_target.backend.clone();
            let directory = active_target.directory.clone();
            self.dirty = false;
            self.failure = None;
            self.read = Some(SavedReadFlight {
                id: request_id,
                backend: backend.clone(),
                directory: directory.clone(),
                _cancel: cancel,
                reply,
            });
            let (reads, wake) = (reads.clone(), wake.clone());
            platform::spawn(async move {
                let Some(_slot) = reads.visible(&cancelled).await else {
                    return;
                };
                if let Some(result) = platform::reads::cancellable(
                    &cancelled,
                    backend.saved_permissions(directory.as_deref()),
                )
                .await
                {
                    let outcome = result.map_err(|err| SavedFailure::from_error(&err));
                    let _ = out.try_send((request_id, outcome));
                    wake();
                }
            });
            changed = true;
        }
        changed
    }
}

pub(super) fn resolve_saved_target(s: &State) -> SavedTargetState {
    if s.screen.is_launcher() {
        let Some(backend) = s
            .screen
            .launcher()
            .and_then(crate::launcher::Launcher::project_backend)
            .filter(|backend| !backend.workspace.is_empty())
        else {
            return SavedTargetState::None;
        };
        return SavedTargetState::Ready(SavedTarget {
            backend,
            directory: None,
            online: true,
        });
    }

    let backend = s
        .status_permissions
        .backend
        .as_ref()
        .or(s.status_permissions.session_backend.as_ref())
        .filter(|backend| !backend.workspace.is_empty())
        .cloned()
        .or_else(|| {
            s.screen
                .launcher()
                .and_then(crate::launcher::Launcher::project_backend)
                .filter(|backend| !backend.workspace.is_empty())
        });
    let Some(backend) = backend else {
        return SavedTargetState::None;
    };

    if crate::git::placement_unconfirmed(s) || crate::chat::reader::placement_pending(s) {
        return SavedTargetState::Pending;
    }

    let online = if s.status_permissions.backend.is_some()
        || s.status_permissions.session_backend.is_some()
    {
        s.status_permissions.online
    } else {
        !s.phase.unavailable_or_stopped() && !s.stream_offline
    };

    let git_matches = s
        .git
        .owner
        .as_ref()
        .is_some_and(|owner| owner.workspace_id() == backend.workspace);
    let project_root = s
        .screen
        .launcher()
        .and_then(|launcher| launcher.project.as_ref())
        .filter(|project| project.id == backend.workspace)
        .map(|project| project.path.as_str());
    let raw_session_dir = backend
        .session_directory
        .as_deref()
        .filter(|dir| !dir.is_empty());
    let git_slug = git_matches.then(|| crate::git::placement(s)).flatten();
    let inventory = git_matches
        .then(|| crate::git::worktrees_inventory(s))
        .flatten();

    let directory = if let Some(slug) = git_slug
        && !slug.is_empty()
        && slug != "root"
    {
        if let Some(tree) =
            inventory.and_then(|inv| inv.trees.iter().find(|t| !t.missing && t.slug == slug))
        {
            Some(tree.directory.clone())
        } else if let Some(dir) = raw_session_dir {
            Some(dir.to_owned())
        } else {
            return SavedTargetState::Pending;
        }
    } else if let Some(dir) = raw_session_dir {
        let is_root =
            project_root.is_some_and(|root| codenomad_client::same_server_path(dir, root))
                || inventory.is_some_and(|inv| {
                    inv.trees.iter().any(|tree| {
                        tree.slug == "root"
                            && (codenomad_client::same_server_path(dir, &tree.directory)
                                || tree.service_directory.as_deref().is_some_and(|svc| {
                                    codenomad_client::same_server_path(dir, svc)
                                }))
                    })
                });
        (!is_root).then(|| dir.to_owned())
    } else {
        None
    };

    SavedTargetState::Ready(SavedTarget {
        backend,
        directory,
        online,
    })
}

pub(super) fn has_section(s: &State) -> bool {
    !matches!(resolve_saved_target(s), SavedTargetState::None)
}

fn saved_rule_key(s: &State, index: usize, key: &mut String) {
    use std::fmt::Write;
    if let Some(item) = s.status_permissions.saved.item(index) {
        let _ = write!(key, "permission-saved-rule-{index}-{}", item.id);
    } else {
        let _ = write!(key, "permission-saved-rule-{index}");
    }
}

fn saved_rule_row(s: &State, index: usize) -> Option<status_panel::SavedRuleRow<'_>> {
    s.status_permissions
        .saved
        .item(index)
        .map(|item| status_panel::SavedRuleRow {
            action: item.action.as_str(),
            resource: item.resource.as_str(),
        })
}

pub(super) fn view(s: &State, show_divider: bool) -> Option<El> {
    let target_state = resolve_saved_target(s);
    if matches!(target_state, SavedTargetState::None) {
        return None;
    }
    let saved = &s.status_permissions.saved;
    let title = strings::t("permissions.saved.title");
    let rtl = catalogue::direction(strings::locale()) == "rtl";
    let (online, target_pending) = match &target_state {
        SavedTargetState::Ready(target) => (target.online, false),
        SavedTargetState::Pending => (false, true),
        SavedTargetState::None => return None,
    };
    let can_reload = online && !target_pending && !saved.loading();
    let count = saved
        .open
        .then(|| saved.snapshot.as_ref().map(|snap| snap.items.len()))
        .flatten();
    let reload = saved.open.then(|| {
        let scope = s.input_scope.clone();
        (
            strings::t("permissions.saved.reload"),
            !can_reload,
            Box::new(move |s: &mut State, _tx: &mut Tx| {
                if s.current_scope(&scope) {
                    s.status_permissions.saved.retry();
                }
            }) as Box<dyn Fn(&mut State, &mut Tx)>,
        )
    });

    let content = saved.open.then(|| {
        if target_pending || (saved.loading() && saved.snapshot.is_none()) {
            feedback::inline_status(strings::t("permissions.saved.loading"))
                .key("permission-saved-loading")
        } else if let Some(failure) = saved.failure {
            let retry_btn = layout::button(
                strings::t("permissions.saved.retry"),
                !can_reload,
                screen::action(&s.input_scope, |s| {
                    s.status_permissions.saved.retry();
                }),
            )
            .key("permission-saved-retry");
            col()
                .full_width()
                .separate(Space::Xs)
                .child(
                    feedback::inline_error(strings::t(failure.message_key()))
                        .key("permission-saved-error"),
                )
                .child(layout::action_row().child(retry_btn))
        } else if let Some(snapshot) = &saved.snapshot {
            if snapshot.items.is_empty() {
                feedback::inline_status(strings::t("permissions.saved.empty"))
                    .key("permission-saved-empty")
            } else {
                status_panel::saved_permissions_list::<State>(
                    title,
                    snapshot.items.len(),
                    saved.version,
                    rtl,
                    saved_rule_key,
                    saved_rule_row,
                )
            }
        } else if !online {
            let retry_btn = layout::button(
                strings::t("permissions.saved.retry"),
                true,
                screen::action(&s.input_scope, |s| {
                    s.status_permissions.saved.retry();
                }),
            )
            .key("permission-saved-retry");
            col()
                .full_width()
                .separate(Space::Xs)
                .child(
                    feedback::inline_error(strings::t("permissions.saved.error"))
                        .key("permission-saved-error"),
                )
                .child(layout::action_row().child(retry_btn))
        } else {
            feedback::inline_status(strings::t("permissions.saved.loading"))
                .key("permission-saved-loading")
        }
    });

    let toggle_scope = s.input_scope.clone();
    Some(status_panel::saved_permissions_disclosure(
        title,
        count,
        saved.open,
        show_divider,
        rtl,
        reload,
        move |s: &mut State, _tx: &mut Tx| {
            if s.current_scope(&toggle_scope) {
                s.status_permissions.saved.toggle();
            }
        },
        content,
    ))
}
