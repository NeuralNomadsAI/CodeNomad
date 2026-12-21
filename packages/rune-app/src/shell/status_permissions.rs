use crate::{State, backend::Backend, platform, screen, strings::t};
use codenomad_client::{
    Receiver, Sender, bounded,
    permission_mode::{Mode, Snapshot, WriteIssue},
};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, info_trigger,
    layout::{self, Layout},
    status_panel,
};
use std::collections::HashMap;

mod saved;

const MODES: [Mode; 2] = [Mode::Autonomous, Mode::Supervised];

fn label(mode: Mode) -> &'static str {
    t(match mode {
        Mode::Autonomous => "permissions.mode.autonomous",
        Mode::Supervised => "permissions.mode.supervised",
    })
}

type Write = (Mode, Receiver<Result<Snapshot, WriteIssue>>);

fn session_key(backend: &Backend) -> Option<(String, String, String)> {
    Some((
        backend.base.clone(),
        backend.client.server_identity()?.to_owned(),
        backend.session.clone(),
    ))
}

fn family_root<'a>(backend: &'a Backend, snapshot: &'a Snapshot) -> &'a str {
    snapshot.root.as_deref().unwrap_or(&backend.session)
}

struct Suspended {
    backend: Backend,
    confirmed: Option<Snapshot>,
    write: Option<Write>,
    checking: Option<(Mode, WriteIssue)>,
}

impl Suspended {
    fn root(&self) -> &str {
        self.confirmed
            .as_ref()
            .map_or(self.backend.session.as_str(), |s| {
                family_root(&self.backend, s)
            })
    }
}

pub(crate) struct Permissions {
    backend: Option<Backend>,
    session_backend: Option<Backend>,
    online: bool,
    revalidating: bool,
    visible: bool,
    expanded: bool,
    info: bool,
    dirty: bool,
    failed: bool,
    confirmed: Option<Snapshot>,
    read: Option<(Sender<()>, Receiver<Option<Snapshot>>)>,
    write: Option<Write>,
    checking: Option<(Mode, WriteIssue)>,
    write_origin: Option<Backend>,
    suspended: Vec<Suspended>,
    // Only permission-mode responses establish membership. Forks have their own root.
    family_roots: HashMap<(String, String, String), String>,
    family_probe: bool,
    issue: Option<WriteIssue>,
    saved: saved::SavedRules,
    #[cfg(any(test, target_arch = "wasm32"))]
    announced_errors: [Option<&'static str>; 3],
}

impl Default for Permissions {
    fn default() -> Self {
        Self {
            backend: None,
            session_backend: None,
            online: false,
            revalidating: false,
            visible: false,
            expanded: true,
            info: false,
            dirty: false,
            failed: false,
            confirmed: None,
            read: None,
            write: None,
            checking: None,
            write_origin: None,
            suspended: Vec::new(),
            family_roots: HashMap::new(),
            family_probe: false,
            issue: None,
            saved: saved::SavedRules::default(),
            #[cfg(any(test, target_arch = "wasm32"))]
            announced_errors: [None, None, None],
        }
    }
}

impl Permissions {
    pub(crate) fn detach(&mut self) {
        *self = Self {
            expanded: self.expanded,
            suspended: std::mem::take(&mut self.suspended),
            family_roots: std::mem::take(&mut self.family_roots),
            ..Self::default()
        };
    }

    pub(crate) fn detach_workspace(&mut self, workspace_id: &str) {
        self.suspended
            .retain(|p| p.backend.workspace != workspace_id);
        let matches_mode = self
            .backend
            .as_ref()
            .is_some_and(|backend| backend.workspace == workspace_id);
        let matches_session = self
            .session_backend
            .as_ref()
            .is_some_and(|backend| backend.workspace == workspace_id);
        if matches_mode || matches_session {
            self.detach();
        } else {
            self.saved.reset_for_workspace(workspace_id);
        }
    }

    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        if self.pending_write()
            && let Some(previous) = self.backend.as_ref().or(self.write_origin.as_ref())
        {
            if backend.is_none_or(|next| {
                previous.session == next.session && Self::same_server(previous, next)
            }) {
                self.online(false);
                return;
            }
            // Keep the PUT's origin until a member of its family confirms the mode.
            self.suspended.push(Suspended {
                backend: self.write_origin.as_ref().unwrap_or(previous).clone(),
                confirmed: self.confirmed.take(),
                write: self.write.take(),
                checking: self.checking.take(),
            });
        }
        self.detach();
        let Some(next) = backend.filter(|_| !self.suspended.is_empty()) else {
            return;
        };
        let known_root = session_key(next).and_then(|key| self.family_roots.get(&key));
        let root: &str = known_root.unwrap_or(&next.session);
        if let Some(index) = self.suspended.iter().position(|p| {
            (p.backend.session == next.session || p.root() == root)
                && Self::same_server(&p.backend, next)
        }) {
            self.backend = Some(next.clone());
            self.resume(index);
            self.online(false);
        } else if known_root.is_none()
            && self
                .suspended
                .iter()
                .any(|p| Self::same_server(&p.backend, next))
        {
            // Until the first GET, this session may belong to any pending family.
            self.family_probe = true;
        }
    }

    fn resume(&mut self, index: usize) {
        let pending = self.suspended.swap_remove(index);
        self.write_origin = Some(pending.backend);
        self.confirmed = pending.confirmed;
        self.write = pending.write;
        self.checking = pending.checking;
    }

    pub(crate) fn bind(&mut self, backend: &Backend) {
        let previous = self.backend.as_ref().or(self.session_backend.as_ref());
        if previous.is_none_or(|prev| !prev.same_session_scope(backend)) {
            self.attach(Some(backend));
        }
        self.session_backend = (!backend.workspace.is_empty()).then(|| backend.clone());
        self.backend = (backend.session.starts_with("ses")
            && backend.session.len() > 3
            && !backend.session.starts_with("ses_cn_schedule_")
            && backend.client.supports("conversation-permissions"))
        .then(|| backend.clone());
        self.family_probe &= self.backend.is_some();
    }

    fn same_server(previous: &Backend, backend: &Backend) -> bool {
        previous.base == backend.base
            && (previous.client.same_connection(&backend.client)
                || previous
                    .client
                    .server_identity()
                    .is_some_and(|id| backend.client.server_identity() == Some(id)))
    }

    pub(crate) fn online(&mut self, online: bool) {
        self.online = online;
        self.dirty = true;
        if !online {
            self.revalidating = true;
            self.read = None;
            self.saved.cancel_inflight();
        } else if self.saved.open {
            self.saved.dirty = true;
        }
    }

    pub(crate) fn synchronized(&mut self) {
        if !self.online {
            self.online(true);
        }
    }

    pub(crate) fn invalidate(&mut self, root: Option<&str>) {
        if let Some(backend) = &self.backend
            && root.is_none_or(|root| {
                let origin = self.write_origin.as_ref().unwrap_or(backend);
                self.confirmed
                    .as_ref()
                    .is_none_or(|snapshot| family_root(origin, snapshot) == root)
            })
        {
            self.dirty = true;
        }
    }

    fn show_mode(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.dirty = true;
            if !visible {
                self.info = false;
                if self.checking.is_none() && !self.family_probe {
                    self.read = None;
                }
            }
        }
    }

    pub(crate) fn show(&mut self, visible: bool) {
        self.show_mode(visible);
        if !visible {
            self.saved.suspend();
        }
    }

    pub(crate) fn writing(&self) -> bool {
        self.write.is_some()
    }

    #[cfg(test)]
    pub(crate) fn fixture_writing(&mut self, writing: bool) {
        self.write = writing.then(|| {
            let (_tx, rx) = bounded(1);
            (Mode::Autonomous, rx)
        });
    }

    #[cfg(test)]
    pub(crate) fn fixture_bind(&mut self, backend: Backend) {
        self.backend = Some(backend);
        self.online = true;
        self.visible = true;
        self.expanded = false;
    }

    pub(super) fn has_backend(&self) -> bool {
        self.backend.is_some()
    }

    #[cfg(test)]
    pub(super) fn set_test_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
    }

    pub(crate) fn settling(&self) -> bool {
        self.family_probe || self.pending_write()
    }

    fn pending_write(&self) -> bool {
        self.writing()
            || self
                .checking
                .is_some_and(|(_, issue)| !self.failed || matches!(issue, WriteIssue::Unconfirmed))
    }

    fn available(&self) -> bool {
        self.online
            && self.visible
            && !self.dirty
            && !self.failed
            && self.read.is_none()
            && self.write.is_none()
            && self.checking.is_none()
    }

    fn change(s: &mut State, mode: Mode) {
        if !demand(s)
            || s.composer.pending()
            || s.screen.launcher().is_some_and(|launcher| launcher.pending)
            || crate::git::placement_unconfirmed(s)
            || !s.status_permissions.available()
            || s.status_permissions
                .confirmed
                .as_ref()
                .is_none_or(|snapshot| snapshot.mode == mode)
        {
            return;
        }
        s.status_permissions.write(mode, &s.wake);
    }

    fn write(&mut self, mode: Mode, wake: &rune::Waker) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let wake = wake.clone();
        let (out, reply) = bounded(1);
        self.issue = None;
        self.write = Some((mode, reply));
        platform::spawn(async move {
            let _ = out.try_send(backend.set_permission_mode(mode).await);
            wake();
        });
    }

    fn poll(&mut self, reads: &platform::reads::Reads, wake: &rune::Waker) -> bool {
        let mut changed = false;
        if let Some((wanted, reply)) = &self.write
            && let Some(result) = arrived(reply, Err(WriteIssue::Unconfirmed))
        {
            match result {
                Ok(mut snapshot) => {
                    if let Some(origin) = &self.write_origin
                        && self
                            .backend
                            .as_ref()
                            .is_some_and(|b| b.session != origin.session)
                        && snapshot.root.is_none()
                    {
                        snapshot.root = Some(origin.session.clone());
                    }
                    self.confirmed = Some(snapshot);
                }
                Err(issue) => {
                    self.failed = false;
                    self.checking = Some((*wanted, issue));
                }
            }
            self.write = None;
            self.dirty = true;
            changed = true;
        }
        if let Some((_, reply)) = &self.read
            && let Some(snapshot) = arrived(reply, None)
        {
            self.read = None;
            if !self.dirty {
                let snapshot = match (&self.backend, &self.confirmed, self.checking) {
                    (Some(backend), Some(last), Some(_)) => {
                        let origin = self.write_origin.as_ref().unwrap_or(backend);
                        snapshot
                            .filter(|next| family_root(backend, next) == family_root(origin, last))
                    }
                    _ => snapshot,
                };
                self.failed = snapshot.is_none();
                if let Some(snapshot) = snapshot {
                    self.revalidating = false;
                    self.family_probe = false;
                    if let Some(backend) = &self.backend
                        && let Some(key) = session_key(backend)
                    {
                        self.family_roots
                            .insert(key, family_root(backend, &snapshot).to_owned());
                    }
                    // A newly discovered sibling may have a PUT still in flight.
                    if self.checking.is_none()
                        && let Some(backend) = &self.backend
                        && let Some(index) = self.suspended.iter().position(|p| {
                            p.root() == family_root(backend, &snapshot)
                                && Self::same_server(&p.backend, backend)
                        })
                    {
                        self.resume(index);
                    }
                    if let Some((wanted, issue)) = self.checking.take() {
                        self.issue = (snapshot.mode != wanted).then_some(issue);
                    }
                    self.confirmed = Some(snapshot);
                } else if let Some((_, issue)) = self.checking {
                    self.issue = Some(issue);
                }
            }
            changed = true;
        }
        if !self.settling() {
            self.write_origin = None;
        }
        if self.dirty
            && (self.visible || self.checking.is_some() || self.family_probe)
            && self.online
            && self.read.is_none()
            && self.write.is_none()
            && let Some(backend) = self.backend.clone()
        {
            let (cancel, cancelled) = bounded(1);
            let (out, reply) = bounded(1);
            self.dirty = false;
            self.read = Some((cancel, reply));
            let (reads, wake) = (reads.clone(), wake.clone());
            platform::spawn(async move {
                let Some(_slot) = reads.background(&cancelled).await else {
                    return;
                };
                if let Some(result) =
                    platform::reads::cancellable(&cancelled, backend.permission_mode()).await
                {
                    let _ = out.try_send(result.ok());
                    wake();
                }
            });
            changed = true;
        }
        changed
    }

    fn unconfirmed(&self) -> bool {
        !self.online || self.revalidating || self.failed
    }

    fn issue_key(&self) -> Option<&'static str> {
        self.issue.as_ref().map(|issue| match issue {
            WriteIssue::Unverified => "permissions.blockUnverified",
            WriteIssue::Unconfirmed => "permissions.changeFailed",
        })
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn new_errors(&mut self) -> impl Iterator<Item = &'static str> + use<> {
        let present = [
            self.issue_key(),
            (self.visible && self.failed).then_some("permissions.unconfirmed"),
            (self.saved.visible && self.saved.open)
                .then(|| self.saved.error_key())
                .flatten(),
        ];
        let announced = std::mem::replace(&mut self.announced_errors, present);
        present.into_iter().zip(announced).filter_map(
            |(key, previous)| {
                if key == previous { None } else { key }
            },
        )
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

fn arrived<T>(reply: &Receiver<T>, fallback: T) -> Option<T> {
    match reply.try_recv() {
        Ok(value) => Some(value),
        Err(codenomad_client::TryRecvError::Closed) => Some(fallback),
        Err(codenomad_client::TryRecvError::Empty) => None,
    }
}

fn section_visible(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return false;
    }
    if s.panel_scripts.covers_status() {
        return false;
    }
    !super::launcher_replaces_project(s)
        && s.shell.visible(1)
        && !crate::preview::is_active_sidecar(s)
        && super::right_panel::effective_active_tab(s) == crate::workspace::RightPanelTab::Status
        && !super::right_panel_customize::current()
            .is_section_hidden(super::right_panel_customize::SECTION_PERMISSIONS)
}

fn demand(s: &State) -> bool {
    !s.screen.is_launcher() && section_visible(s)
}

pub(super) fn customizable_in_panel(s: &State) -> bool {
    saved::has_section(s)
}

pub(crate) fn poll(s: &mut State, _tx: &mut rune::Tx) -> bool {
    #[cfg(target_arch = "wasm32")]
    let locale = crate::settings::locale(s);
    let section_shown = section_visible(s);
    let demanded = !s.screen.is_launcher() && section_shown;
    let saved_demanded = section_shown && s.status_permissions.expanded;
    let saved_plan = saved::inspect_for_poll(s);
    s.status_permissions.show_mode(demanded);
    let owner = &mut s.status_permissions;
    let mut changed = owner.poll(&s.reads, &s.wake);
    let (saved_changed, unauthorized) =
        owner
            .saved
            .apply_poll(saved_demanded, saved_plan, &s.reads, &s.wake);
    changed |= saved_changed;
    #[cfg(target_arch = "wasm32")]
    {
        let words = crate::strings::with_locale(locale, || {
            owner.new_errors().map(t).collect::<Vec<_>>().join("\n")
        });
        if !words.is_empty() {
            layout::announce_polite(_tx, words);
        }
    }
    if let Some(expired) = unauthorized {
        super::handle_unauthorized(s, &expired);
        changed = true;
    }
    changed
}

impl Permissions {
    pub(crate) fn confirmation(&self, scope: &std::rc::Rc<()>) -> Option<El> {
        if !self.settling() {
            return None;
        }
        if !self.unconfirmed() {
            return Some(
                rune_theme_codenomad::chip::status_badge(t("permissions.applying"))
                    .key("permission-confirmation-status"),
            );
        }
        Some(
            layout::action_row()
                .child(
                    rune_theme_codenomad::chip::status_badge(t("permissions.unconfirmed"))
                        .key("permission-confirmation-status"),
                )
                .child(self.retry_button(scope)),
        )
    }

    fn retry_button(&self, scope: &std::rc::Rc<()>) -> El {
        layout::button(
            t("permissions.retry"),
            !self.online || self.read.is_some() || self.writing(),
            screen::action(scope, |s| s.status_permissions.dirty = true),
        )
    }
}

fn retry(s: &State) -> El {
    s.status_permissions.retry_button(&s.input_scope)
}

#[cfg(test)]
pub(super) fn view(s: &State) -> Option<El> {
    view_in_panel(s, false)
}

pub(super) fn view_in_panel(s: &State, _show_empty: bool) -> Option<El> {
    let owner = &s.status_permissions;
    let has_mode = owner.backend.is_some();
    if !owner.expanded && !has_mode && !saved::has_section(s) {
        return None;
    }
    let title = t("permissions.title");
    let info_button = has_mode.then(|| {
        let info = t("permissions.info.label");
        let help = [
            (label(Mode::Autonomous), t("permissions.info.autonomous")),
            (label(Mode::Supervised), t("permissions.info.supervised")),
            ("", t("permissions.info.scope")),
        ];
        info_trigger::structured_tip(
            info,
            &help,
            owner.info,
            screen::action(&s.input_scope, |s| {
                s.status_permissions.info = !s.status_permissions.info;
            }),
        )
        .key("permission-mode-info")
    });
    let mode = has_mode
        .then(|| owner.confirmed.as_ref().map(|snapshot| snapshot.mode))
        .flatten();
    let applying = has_mode && (owner.writing() || (owner.checking.is_some() && !owner.failed));
    let status = if !has_mode {
        None
    } else if owner.unconfirmed() {
        Some(t("permissions.unconfirmed"))
    } else if applying {
        Some(t("permissions.applying"))
    } else {
        None
    };
    let collapsed_summary = if owner.expanded || !has_mode {
        None
    } else {
        let parts: Vec<&str> = [mode.map(label), status].into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    };
    let body = if owner.expanded {
        let mut body = col().full_width().separate(Space::Xs);
        let mut has_body = false;
        if has_mode {
            if mode.is_some() {
                has_body = true;
                body = body.child(
                    status_panel::permissions_toggle(
                        title,
                        MODES.map(label),
                        MODES.iter().position(|candidate| Some(*candidate) == mode),
                        !owner.available(),
                        crate::strings::locale(),
                        {
                            let scope = s.input_scope.clone();
                            move |s: &mut State, index| {
                                if s.current_scope(&scope)
                                    && s.status_permissions.expanded
                                    && let Some(&mode) = MODES.get(index)
                                {
                                    Permissions::change(s, mode);
                                }
                            }
                        },
                    )
                    .key("permission-mode"),
                );
            } else if owner.failed {
                has_body = true;
                body =
                    body.child(layout::action_row().child(retry(s).key("permission-mode-retry")));
            }
            if let Some(status) = status {
                has_body = true;
                body = body.child(
                    rune_theme_codenomad::chip::status_badge(status).key("permission-mode-status"),
                );
            }
            if owner.failed && mode.is_some() {
                has_body = true;
                body = body.child(retry(s).key("permission-mode-retry"));
            }
            if let Some(key) = owner.issue_key() {
                has_body = true;
                body = body.child(
                    rune_theme_codenomad::feedback::inline_error(t(key))
                        .key("permission-mode-error"),
                );
            }
        }
        let saved_el = saved::view(s, has_body);
        if !has_mode && saved_el.is_none() {
            return None;
        }
        if let Some(saved_el) = saved_el {
            has_body = true;
            body = body.child(saved_el);
        }
        has_body.then_some(body)
    } else {
        None
    };
    Some(super::right_panel::status_section_with_header(
        s,
        "status-permissions",
        title,
        owner.expanded,
        None,
        collapsed_summary.as_deref(),
        info_button,
        body,
        screen::action(&s.input_scope, |s| {
            s.status_permissions.expanded = !s.status_permissions.expanded;
            s.status_permissions.info = false;
            if !s.status_permissions.expanded {
                s.status_permissions.saved.suspend();
            } else if s.status_permissions.saved.open {
                s.status_permissions.saved.dirty = true;
            }
        }),
    ))
}
