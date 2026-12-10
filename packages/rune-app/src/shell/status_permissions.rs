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

const MODES: [Mode; 2] = [Mode::Autonomous, Mode::Supervised];

fn label(mode: Mode) -> &'static str {
    t(match mode {
        Mode::Autonomous => "permissions.mode.autonomous",
        Mode::Supervised => "permissions.mode.supervised",
    })
}

pub(crate) struct Permissions {
    backend: Option<Backend>,
    online: bool,
    revalidating: bool,
    visible: bool,
    expanded: bool,
    info: bool,
    dirty: bool,
    failed: bool,
    confirmed: Option<Snapshot>,
    read: Option<(Sender<()>, Receiver<Option<Snapshot>>)>,
    write: Option<(Mode, Receiver<Result<Snapshot, WriteIssue>>)>,
    checking: Option<(Mode, WriteIssue)>,
    issue: Option<WriteIssue>,
    #[cfg(any(test, target_arch = "wasm32"))]
    announced_errors: [Option<&'static str>; 2],
}

impl Default for Permissions {
    fn default() -> Self {
        Self {
            backend: None,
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
            issue: None,
            #[cfg(any(test, target_arch = "wasm32"))]
            announced_errors: [None, None],
        }
    }
}

impl Permissions {
    pub(crate) fn detach(&mut self) {
        *self = Self {
            expanded: self.expanded,
            ..Self::default()
        };
    }

    pub(crate) fn detach_workspace(&mut self, workspace_id: &str) {
        if self
            .backend
            .as_ref()
            .is_some_and(|backend| backend.workspace == workspace_id)
        {
            self.detach();
        }
    }

    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        if !self.settling() || backend.is_some_and(|backend| !self.same_session(backend)) {
            self.detach();
        } else {
            self.online(false);
        }
    }

    pub(crate) fn bind(&mut self, backend: &Backend) {
        if self.backend.as_ref().is_none_or(|previous| {
            previous.session != backend.session
                || previous.workspace != backend.workspace
                || previous.base != backend.base
                || !previous.client.same_connection(&backend.client)
        }) {
            self.attach(Some(backend));
        }
        self.backend = (backend.session.starts_with("ses")
            && backend.session.len() > 3
            && !backend.session.starts_with("ses_cn_schedule_")
            && backend.client.supports("conversation-permissions"))
        .then(|| backend.clone());
    }

    fn same_session(&self, backend: &Backend) -> bool {
        self.backend.as_ref().is_some_and(|previous| {
            previous.session == backend.session
                && previous.base == backend.base
                && (previous.client.same_connection(&backend.client)
                    || previous
                        .client
                        .server_identity()
                        .is_some_and(|id| backend.client.server_identity() == Some(id)))
        })
    }

    pub(crate) fn online(&mut self, online: bool) {
        self.online = online;
        self.dirty = true;
        if !online {
            self.revalidating = true;
            self.read = None;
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
                self.confirmed.as_ref().is_none_or(|snapshot| {
                    snapshot.root.as_deref().unwrap_or(&backend.session) == root
                })
            })
        {
            self.dirty = true;
        }
    }

    pub(crate) fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.dirty = true;
            if !visible {
                self.info = false;
                if self.checking.is_none() {
                    self.read = None;
                }
            }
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
                Ok(snapshot) => self.confirmed = Some(snapshot),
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
                self.failed = snapshot.is_none();
                if let Some(snapshot) = snapshot {
                    self.revalidating = false;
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
        if self.dirty
            && (self.visible || self.checking.is_some())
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

fn demand(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return false;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if s.panel_scripts.covers_status() {
        return false;
    }
    !s.screen.is_launcher()
        && !super::launcher_replaces_project(s)
        && s.shell.visible(1)
        && !crate::preview::is_active_sidecar(s)
        && super::right_panel::effective_active_tab(s) == crate::workspace::RightPanelTab::Status
        && !super::right_panel_customize::current()
            .is_section_hidden(super::right_panel_customize::SECTION_PERMISSIONS)
}

pub(crate) fn poll(s: &mut State, _tx: &mut rune::Tx) -> bool {
    #[cfg(target_arch = "wasm32")]
    let locale = crate::settings::locale(s);
    let demanded = demand(s);
    s.status_permissions.show(demanded);
    let owner = &mut s.status_permissions;
    let changed = owner.poll(&s.reads, &s.wake);
    #[cfg(target_arch = "wasm32")]
    {
        let words = crate::strings::with_locale(locale, || {
            owner.new_errors().map(t).collect::<Vec<_>>().join("\n")
        });
        if !words.is_empty() {
            layout::announce_polite(_tx, words);
        }
    }
    changed
}

pub(crate) fn confirmation(s: &State) -> Option<El> {
    let owner = &s.status_permissions;
    if !owner.settling() {
        return None;
    }
    if !owner.unconfirmed() {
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
            .child(retry(s)),
    )
}

fn retry(s: &State) -> El {
    layout::button(
        t("permissions.retry"),
        !s.status_permissions.online
            || s.status_permissions.read.is_some()
            || s.status_permissions.writing(),
        screen::action(&s.input_scope, |s| s.status_permissions.dirty = true),
    )
}

#[cfg(test)]
pub(super) fn view(s: &State) -> Option<El> {
    view_in_panel(s, false)
}

pub(super) fn view_in_panel(s: &State, _show_empty: bool) -> Option<El> {
    let owner = &s.status_permissions;
    owner.backend.as_ref()?;
    let title = t("permissions.title");
    let info = t("permissions.info.label");
    let help = [
        (label(Mode::Autonomous), t("permissions.info.autonomous")),
        (label(Mode::Supervised), t("permissions.info.supervised")),
        ("", t("permissions.info.scope")),
    ];
    let info_button = info_trigger::structured_tip(
        info,
        &help,
        owner.info,
        screen::action(&s.input_scope, |s| {
            s.status_permissions.info = !s.status_permissions.info;
        }),
    )
    .key("permission-mode-info");
    let mode = owner.confirmed.as_ref().map(|snapshot| snapshot.mode);
    let applying = owner.writing() || (owner.checking.is_some() && !owner.failed);
    let status = if owner.unconfirmed() {
        Some(t("permissions.unconfirmed"))
    } else if applying {
        Some(t("permissions.applying"))
    } else {
        None
    };
    let collapsed_summary = if owner.expanded {
        None
    } else {
        let parts: Vec<&str> = [mode.map(label), status].into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    };
    let mut body = col().full_width().separate(Space::Xs);
    let mut has_body = false;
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
        body = body.child(layout::action_row().child(retry(s).key("permission-mode-retry")));
    }
    if let Some(status) = status {
        has_body = true;
        body = body
            .child(rune_theme_codenomad::chip::status_badge(status).key("permission-mode-status"));
    }
    if owner.failed && mode.is_some() {
        has_body = true;
        body = body.child(retry(s).key("permission-mode-retry"));
    }
    if let Some(key) = owner.issue_key() {
        has_body = true;
        body = body.child(
            rune_theme_codenomad::feedback::inline_error(t(key)).key("permission-mode-error"),
        );
    }
    Some(super::right_panel::status_section_with_header(
        s,
        "status-permissions",
        title,
        owner.expanded,
        None,
        collapsed_summary.as_deref(),
        Some(info_button),
        (owner.expanded && has_body).then_some(body),
        screen::action(&s.input_scope, |s| {
            s.status_permissions.expanded = !s.status_permissions.expanded;
            s.status_permissions.info = false;
        }),
    ))
}
