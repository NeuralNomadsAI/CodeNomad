use crate::{State, backend::Backend, platform, screen, strings};
use codenomad_client::{
    Receiver, Sender, TryRecvError,
    agent_api::{SavedPermission, SavedPermissions, SavedPermissionsError},
    bounded,
    http::Http,
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space, catalogue, feedback,
    layout::{self, Layout},
    status_panel,
};
use std::borrow::Cow;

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
    fn from_error(err: &codenomad_client::history::Error) -> Self {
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

struct BoundTarget {
    backend: Backend,
    directory: Option<String>,
}

impl BoundTarget {
    fn matches(&self, target: &BorrowedTarget<'_>) -> bool {
        self.backend.base == target.base
            && self.backend.workspace == target.workspace
            && self.backend.client.same_connection(target.client)
            && self.directory.as_deref() == target.directory.as_deref()
    }
}

enum TargetSource<'a> {
    Launcher(&'a crate::launcher::Launcher),
    Session(&'a Backend),
}

impl TargetSource<'_> {
    fn to_backend(&self) -> Option<Backend> {
        match self {
            Self::Launcher(launcher) => launcher.project_backend(),
            Self::Session(backend) => Some((*backend).clone()),
        }
    }
}

struct BorrowedTarget<'a> {
    base: &'a str,
    workspace: &'a str,
    client: &'a Http,
    directory: Option<Cow<'a, str>>,
    online: bool,
    source: TargetSource<'a>,
}

enum TargetState<'a> {
    None,
    AuthRequired,
    Revoked,
    Removed,
    Pending,
    Ready(BorrowedTarget<'a>),
}

pub(super) enum PollPlan {
    Idle,
    ClearAndClose,
    HoldAuthError,
    Revoked,
    CheckoutRemoved,
    Pending,
    Ready {
        online: bool,
        rebind: Option<BoundTarget>,
    },
}

struct SavedReadFlight {
    _cancel: Sender<()>,
    reply: Receiver<Result<SavedPermissions, SavedFailure>>,
}

#[derive(Default)]
pub(super) struct SavedRules {
    pub(super) open: bool,
    pub(super) dirty: bool,
    pub(super) visible: bool,
    bound: Option<BoundTarget>,
    read: Option<SavedReadFlight>,
    pub(super) snapshot: Option<SavedPermissions>,
    pub(super) version: u64,
    pub(super) failure: Option<SavedFailure>,
}

impl SavedRules {
    pub(super) fn is_idle(&self) -> bool {
        self.bound.is_none()
            && self.read.is_none()
            && self.snapshot.is_none()
            && self.failure.is_none()
            && !self.dirty
    }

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

    fn auth_error_for(&self, workspace_id: &str) -> bool {
        self.open
            && self.failure == Some(SavedFailure::Unauthorized)
            && self
                .bound
                .as_ref()
                .is_some_and(|bound| bound.backend.workspace == workspace_id)
    }

    fn matches_target(&self, target: &BorrowedTarget<'_>) -> bool {
        self.bound
            .as_ref()
            .is_some_and(|bound| bound.matches(target))
    }

    pub(super) fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.failure = None;
            self.dirty = true;
        } else {
            self.read = None;
            self.bound = None;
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
        self.read = None;
        self.failure = None;
        self.dirty = true;
    }

    pub(super) fn cancel_inflight(&mut self) -> bool {
        if self.read.take().is_some() {
            if self.open {
                self.dirty = true;
            }
            true
        } else {
            false
        }
    }

    pub(super) fn suspend(&mut self) -> bool {
        self.visible = false;
        self.cancel_inflight()
    }

    pub(super) fn reset_for_workspace(&mut self, workspace_id: &str) {
        if self
            .bound
            .as_ref()
            .is_some_and(|bound| bound.backend.workspace == workspace_id)
        {
            *self = Self::default();
        }
    }

    fn clear_for_target_change(&mut self) {
        self.read = None;
        self.bound = None;
        self.snapshot = None;
        self.failure = None;
        self.version = self.version.wrapping_add(1);
    }

    #[cfg(test)]
    pub(super) fn fixture_loaded(
        &mut self,
        backend: Backend,
        directory: Option<String>,
        snapshot: SavedPermissions,
    ) {
        self.open = true;
        self.visible = true;
        self.dirty = false;
        self.read = None;
        self.failure = None;
        self.bound = Some(BoundTarget { backend, directory });
        self.snapshot = Some(snapshot);
        self.version = self.version.wrapping_add(1);
    }

    pub(super) fn apply_poll(
        &mut self,
        visible: bool,
        plan: PollPlan,
        reads: &platform::reads::Reads,
        wake: &rune::Waker,
    ) -> (bool, Option<Backend>) {
        let mut changed = false;
        if self.visible != visible {
            self.visible = visible;
            if !visible {
                changed |= self.cancel_inflight();
            } else if self.open && self.snapshot.is_none() && self.failure.is_none() {
                self.dirty = true;
            }
        }

        let online = match plan {
            PollPlan::Idle => return (changed, None),
            PollPlan::ClearAndClose => {
                if !self.is_idle() || self.open {
                    self.clear_for_target_change();
                    self.open = false;
                    self.dirty = false;
                    changed = true;
                }
                return (changed, None);
            }
            PollPlan::HoldAuthError => {
                let cleared_read = self.read.take().is_some();
                let cleared_snapshot = self.snapshot.take().is_some();
                if cleared_snapshot {
                    self.version = self.version.wrapping_add(1);
                }
                if cleared_read || cleared_snapshot {
                    changed = true;
                }
                self.dirty = false;
                return (changed, None);
            }
            PollPlan::Revoked => {
                let already_revoked = self.read.is_none()
                    && self.snapshot.is_none()
                    && self.failure == Some(SavedFailure::Error)
                    && self.bound.is_none();
                if !already_revoked {
                    self.clear_for_target_change();
                    self.failure = Some(SavedFailure::Error);
                    changed = true;
                }
                self.dirty = false;
                return (changed, None);
            }
            PollPlan::CheckoutRemoved => {
                let already_removed = self.read.is_none()
                    && self.snapshot.is_none()
                    && self.failure == Some(SavedFailure::WorkspaceUnavailable)
                    && self.bound.is_none();
                if !already_removed {
                    self.clear_for_target_change();
                    self.failure = Some(SavedFailure::WorkspaceUnavailable);
                    changed = true;
                }
                self.dirty = false;
                return (changed, None);
            }
            PollPlan::Pending => {
                if self.bound.is_some()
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
                return (changed, None);
            }
            PollPlan::Ready { online, rebind } => {
                if let Some(next_bound) = rebind {
                    self.clear_for_target_change();
                    self.bound = Some(next_bound);
                    if self.open {
                        self.dirty = true;
                    }
                    changed = true;
                }
                online
            }
        };

        let mut unauthorized = None;
        if let Some(flight) = &self.read {
            let received = match flight.reply.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(TryRecvError::Closed) => Some(Err(SavedFailure::Error)),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(outcome) = received {
                self.read = None;
                if self.visible && self.open {
                    match outcome {
                        Ok(snapshot) => {
                            self.snapshot = Some(snapshot);
                            self.failure = None;
                        }
                        Err(failure) => {
                            self.snapshot = None;
                            self.failure = Some(failure);
                            if failure == SavedFailure::Unauthorized
                                && let Some(bound) = &self.bound
                            {
                                unauthorized = Some(bound.backend.clone());
                            }
                        }
                    }
                    self.version = self.version.wrapping_add(1);
                }
                changed = true;
            }
        }

        if !online {
            changed |= self.cancel_inflight();
            return (changed, unauthorized);
        }

        if self.visible
            && self.open
            && self.dirty
            && self.read.is_none()
            && let Some(bound) = &self.bound
        {
            let (cancel, cancelled) = bounded(1);
            let (out, reply) = bounded(1);
            let backend = bound.backend.clone();
            let directory = bound.directory.clone();
            self.dirty = false;
            self.failure = None;
            self.read = Some(SavedReadFlight {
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
                    let _ = out.try_send(outcome);
                    wake();
                }
            });
            changed = true;
        }
        (changed, unauthorized)
    }
}

/// Zero-allocation presence check for the folded common path and Right-Panel customization.
/// Targets strictly the active conversation on Chat or the opened project root on Launcher.
pub(super) fn has_section(s: &State) -> bool {
    if s.screen.is_launcher() {
        let Some(launcher) = s.screen.launcher() else {
            return false;
        };
        let Some(project) = launcher
            .project
            .as_ref()
            .filter(|project| !project.id.is_empty())
        else {
            return false;
        };
        if launcher.authentication_required {
            return s.status_permissions.saved.auth_error_for(&project.id);
        }
        return launcher.connection.is_some();
    }
    s.status_permissions
        .backend
        .as_ref()
        .or(s.status_permissions.session_backend.as_ref())
        .is_some_and(|backend| !backend.workspace.is_empty())
}

fn resolve_target_ref(s: &State) -> TargetState<'_> {
    let switch_pending = s.screen.launcher().is_some_and(|launcher| launcher.pending)
        || crate::launcher::pending_selection(s).is_some();

    if s.screen.is_launcher() {
        let Some(launcher) = s.screen.launcher() else {
            return TargetState::None;
        };
        let Some(project) = launcher
            .project
            .as_ref()
            .filter(|project| !project.id.is_empty())
        else {
            return TargetState::None;
        };
        if launcher.authentication_required {
            return if s.status_permissions.saved.auth_error_for(&project.id) {
                TargetState::AuthRequired
            } else {
                TargetState::None
            };
        }
        let Some(conn) = launcher.connection.as_ref() else {
            return TargetState::None;
        };
        if conn.client.attestation_revoked() {
            return TargetState::Revoked;
        }
        if switch_pending {
            return TargetState::Pending;
        }
        return TargetState::Ready(BorrowedTarget {
            base: conn.base.as_str(),
            workspace: project.id.as_str(),
            client: &conn.client,
            directory: None,
            online: true,
            source: TargetSource::Launcher(launcher),
        });
    }

    let Some(backend) = s
        .status_permissions
        .backend
        .as_ref()
        .or(s.status_permissions.session_backend.as_ref())
        .filter(|backend| !backend.workspace.is_empty())
    else {
        return TargetState::None;
    };

    if backend.client.attestation_revoked() {
        return TargetState::Revoked;
    }

    if switch_pending
        || crate::git::placement_unconfirmed(s)
        || crate::chat::reader::placement_pending(s)
    {
        return TargetState::Pending;
    }

    let directory = match crate::git::session_checkout(s, backend) {
        crate::git::SessionCheckout::Root => None,
        crate::git::SessionCheckout::Directory(dir) => Some(Cow::Owned(dir)),
        crate::git::SessionCheckout::Pending => return TargetState::Pending,
        crate::git::SessionCheckout::Removed => return TargetState::Removed,
    };

    TargetState::Ready(BorrowedTarget {
        base: backend.base.as_str(),
        workspace: backend.workspace.as_str(),
        client: &backend.client,
        directory,
        online: s.status_permissions.online,
        source: TargetSource::Session(backend),
    })
}

pub(super) fn inspect_for_poll(s: &State) -> PollPlan {
    let saved = &s.status_permissions.saved;
    if !saved.open && saved.is_idle() {
        return PollPlan::Idle;
    }
    match resolve_target_ref(s) {
        TargetState::None => PollPlan::ClearAndClose,
        TargetState::AuthRequired => PollPlan::HoldAuthError,
        TargetState::Revoked => PollPlan::Revoked,
        TargetState::Removed => PollPlan::CheckoutRemoved,
        TargetState::Pending => PollPlan::Pending,
        TargetState::Ready(target) => {
            let rebind = if saved.matches_target(&target) {
                None
            } else {
                let Some(backend) = target.source.to_backend() else {
                    return PollPlan::ClearAndClose;
                };
                Some(BoundTarget {
                    backend,
                    directory: target.directory.map(Cow::into_owned),
                })
            };
            PollPlan::Ready {
                online: target.online,
                rebind,
            }
        }
    }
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

fn loading_view() -> El {
    feedback::inline_status(strings::t("permissions.saved.loading")).key("permission-saved-loading")
}

fn error_view(s: &State, message_key: &'static str, can_retry: bool) -> El {
    let retry_btn = layout::button(
        strings::t("permissions.saved.retry"),
        !can_retry,
        screen::action(&s.input_scope, |s| {
            s.status_permissions.saved.retry();
        }),
    )
    .key("permission-saved-retry");
    col()
        .full_width()
        .separate(Space::Xs)
        .child(feedback::inline_error(strings::t(message_key)).key("permission-saved-error"))
        .child(layout::action_row().child(retry_btn))
}

pub(super) fn view(s: &State, show_divider: bool) -> Option<El> {
    let saved = &s.status_permissions.saved;
    let title = strings::t("permissions.saved.title");
    let rtl = catalogue::direction(strings::locale()) == "rtl";
    let toggle_scope = s.input_scope.clone();
    let on_toggle = move |s: &mut State, _tx: &mut Tx| {
        if s.current_scope(&toggle_scope) {
            s.status_permissions.saved.toggle();
        }
    };

    if !saved.open {
        return has_section(s).then(|| {
            status_panel::saved_permissions_disclosure(
                title,
                None,
                false,
                show_divider,
                rtl,
                None,
                on_toggle,
                None,
            )
        });
    }

    let target_state = resolve_target_ref(s);
    let (can_reload, count, content) = match &target_state {
        TargetState::None => return None,
        TargetState::AuthRequired => (
            false,
            None,
            error_view(s, "permissions.saved.unauthorized", false),
        ),
        TargetState::Revoked => (false, None, error_view(s, "permissions.saved.error", false)),
        TargetState::Removed => (
            false,
            None,
            error_view(s, "permissions.saved.workspaceUnavailable", false),
        ),
        TargetState::Pending => (false, None, loading_view()),
        TargetState::Ready(target) => {
            if !saved.matches_target(target) {
                (false, None, loading_view())
            } else {
                let can_reload = target.online && !saved.loading();
                let count = saved
                    .failure
                    .is_none()
                    .then(|| saved.snapshot.as_ref().map(|snap| snap.items.len()))
                    .flatten();
                let body = if saved.loading() && saved.snapshot.is_none() {
                    loading_view()
                } else if let Some(failure) = saved.failure {
                    error_view(s, failure.message_key(), can_reload)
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
                } else if !target.online {
                    error_view(s, "permissions.saved.error", false)
                } else {
                    loading_view()
                };
                (can_reload, count, body)
            }
        }
    };

    let reload_scope = s.input_scope.clone();
    let reload = Some((
        strings::t("permissions.saved.reload"),
        !can_reload,
        Box::new(move |s: &mut State, _tx: &mut Tx| {
            if s.current_scope(&reload_scope) {
                s.status_permissions.saved.retry();
            }
        }) as Box<dyn Fn(&mut State, &mut Tx)>,
    ));

    Some(status_panel::saved_permissions_disclosure(
        title,
        count,
        true,
        show_divider,
        rtl,
        reload,
        on_toggle,
        Some(content),
    ))
}
