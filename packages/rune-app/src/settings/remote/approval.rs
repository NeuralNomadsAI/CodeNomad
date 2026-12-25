use super::pairing_view::last_seen;
use crate::{backend::Backend, strings::t};
use codenomad_client::{
    Receiver, bounded,
    device_approval::{self, Error, Snapshot},
};
use rune::{El, Waker, col, edit::TextEdit, text};
use rune_theme_codenomad::{
    Space, TextRole, form_controls,
    layout::{self, Layout, literal_field},
    section_header::{self, HeaderScale},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

use super::Preferences;

#[derive(Default)]
pub(in crate::settings) struct Approval {
    owner: Option<(String, u64, u64)>,
    backend: Option<Backend>,
    saved_name: Option<String>,
    online: bool,
    snapshot: Option<Snapshot>,
    dirty: bool,
    read_failed: bool,
    flight: Option<Receiver<(Option<Error>, Result<Snapshot, Error>)>>,
    /// The read in flight repeats a confirmed one: a decision does not wait for it.
    quiet: bool,
    /// The read in flight follows a decision.
    decided: bool,
    error: Option<Error>,
    notified: Option<String>,
}

fn stamp(b: &Backend) -> (String, u64, u64) {
    (
        b.client_id.clone(),
        b.client.drop_generation(),
        b.client.stream_drop_epoch(),
    )
}

impl Approval {
    pub(in crate::settings) fn watches(&self, backend: &Backend) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|target| target.client.same_connection(&backend.client))
    }

    pub(super) fn deciding(&self) -> bool {
        self.decided && self.flight.is_some()
    }

    pub(super) fn available(&self) -> bool {
        self.backend.is_some() && self.online
    }

    pub(super) fn is_saved_server(&self) -> bool {
        self.saved_name.is_some()
    }

    pub(in crate::settings) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(in crate::settings) fn poll(
        &mut self,
        backend: Option<&Backend>,
        saved_name: Option<&str>,
        online: bool,
        wake: &Waker,
    ) -> (bool, bool) {
        let Some(backend) = backend.filter(|b| b.client.supports(device_approval::CAPABILITY))
        else {
            let changed = self.owner.is_some();
            *self = Self::default();
            return (changed, false);
        };
        let next = stamp(backend);
        let target_changed = self.owner.as_ref() != Some(&next);
        if target_changed {
            let notified = (self.owner.as_ref().is_some_and(|owner| owner.0 == next.0))
                .then(|| self.notified.take())
                .flatten();
            *self = Self {
                owner: Some(next),
                backend: Some(backend.clone()),
                notified,
                dirty: true,
                ..Default::default()
            };
        }
        let changed =
            self.online != online || self.saved_name.as_deref() != saved_name || target_changed;
        self.online = online;
        if self.saved_name.as_deref() != saved_name {
            self.saved_name = saved_name.map(str::to_owned);
        }
        if !online {
            let changed = self.flight.take().is_some() || !self.dirty || changed;
            self.dirty = true;
            return (changed, false);
        }
        let mut changed = changed;
        let mut notice = false;
        if let Some(result) = self
            .flight
            .as_ref()
            .and_then(|flight| flight.try_recv().ok())
        {
            self.flight = None;
            let (decision_error, read) = result;
            match read {
                Ok(snapshot) => {
                    let current = snapshot.pending.as_ref().map(|pending| &pending.id);
                    if let Some(id) =
                        current.filter(|id| !self.dirty && self.notified.as_ref() != Some(*id))
                    {
                        self.notified = Some(id.clone());
                        notice = true;
                    }
                    let previous = self.snapshot.as_ref().and_then(|s| s.pending.as_ref());
                    if current != previous.map(|p| &p.id) {
                        self.error = decision_error.filter(|_| current.is_none());
                    } else if decision_error.is_some() || self.read_failed {
                        self.error = decision_error;
                    }
                    self.snapshot = Some(snapshot);
                    self.read_failed = false;
                }
                Err(error) => {
                    // An old snapshot cannot authorize another decision after a failed read.
                    self.read_failed = true;
                    self.error = decision_error.or(Some(error));
                }
            }
            changed = true;
        }
        if self.dirty && self.flight.is_none() {
            self.load(backend, wake, None);
            changed = true;
        }
        (changed, notice)
    }

    fn load(
        &mut self,
        backend: &Backend,
        wake: &Waker,
        decision: Option<(String, Option<String>)>,
    ) {
        self.dirty = false;
        self.quiet = false;
        self.decided = decision.is_some();
        let (out, input) = bounded(1);
        self.flight = Some(input);
        let (backend, wake) = (backend.clone(), wake.clone());
        crate::platform::spawn(async move {
            let error = if let Some((id, code)) = decision {
                device_approval::decide(&backend, &id, code.as_deref())
                    .await
                    .err()
            } else {
                None
            };
            let snapshot = device_approval::snapshot(&backend).await;
            let _ = out.send((error, snapshot)).await;
            wake();
        });
    }

    pub(super) fn reread(&mut self, wake: &Waker) {
        if self.online
            && !self.dirty
            && self.flight.is_none()
            && let Some(backend) = self.backend.clone()
        {
            self.load(&backend, wake, None);
            self.quiet = true;
        }
    }

    fn ready(&self, backend: &Backend, id: &str) -> bool {
        self.owner.as_ref() == Some(&stamp(backend))
            && !self.dirty
            && !self.read_failed
            && (self.flight.is_none() || self.quiet)
            && self.online
            && self
                .snapshot
                .as_ref()
                .and_then(|s| s.pending.as_ref())
                .is_some_and(|p| p.id == id)
    }

    fn decide(&mut self, backend: &Backend, wake: &Waker, id: &str, code: Option<String>) {
        if self.ready(backend, id) {
            self.error = None;
            self.load(backend, wake, Some((id.to_owned(), code)));
        }
    }
}

#[derive(Default)]
pub(super) struct Draft {
    id: String,
    code: TextEdit,
}

fn pending_card<S: 'static>(
    remote: &super::Remote,
    prefs: &Preferences,
    state: &Approval,
    backend: &Backend,
    shared: &Rc<RefCell<Preferences>>,
    access: fn(&mut S) -> Option<&mut super::Remote>,
    edit: fn(&mut S) -> &mut super::Remote,
) -> Option<El> {
    let pending = state.snapshot.as_ref()?.pending.as_ref()?;
    let ready = prefs.can_retry() && !prefs.transport_lost() && state.ready(backend, &pending.id);
    let id = pending.id.clone();
    let owner = stamp(backend);
    let selected = !remote.server.is_local();
    let edit_id = id.clone();
    let empty = TextEdit::default();
    let code = if remote.approval_draft.id == id {
        &remote.approval_draft.code
    } else {
        &empty
    };
    let field = form_controls::build_text_input(
        literal_field(code)
            .label(t("remoteControl.approval.code"))
            .disabled(!ready)
            .on_edit(move |s: &mut S| {
                let draft = &mut edit(s).approval_draft;
                if draft.id != edit_id {
                    *draft = Draft {
                        id: edit_id.clone(),
                        ..Default::default()
                    };
                }
                &mut draft.code
            }),
    )
    .key(&format!("device-approval-code-{id}"));
    let control = |approve, label, disabled| {
        let shared = shared.clone();
        let id = id.clone();
        let owner = owner.clone();
        let click = move |s: &mut S| {
            let Some(remote) = access(s) else { return };
            let code = if approve {
                if remote.approval_draft.id != id
                    || remote.approval_draft.code.text.trim().len() != 6
                {
                    return;
                }
                Some(std::mem::take(&mut remote.approval_draft.code.text))
            } else {
                None
            };
            remote.approval_draft = Draft::default();
            let mut prefs = shared.borrow_mut();
            let online = prefs.can_retry() && !prefs.transport_lost();
            let wake = prefs
                .window_wake
                .clone()
                .filter(|_| selected)
                .or_else(|| prefs.main_wake.clone());
            let approval = if selected {
                &mut remote.approval
            } else {
                &mut prefs.device_approval
            };
            if online
                && let (Some(backend), Some(wake)) = (approval.backend.clone(), wake)
                && stamp(&backend) == owner
            {
                approval.decide(&backend, &wake, &id, code);
            }
        };
        if approve {
            chrome::primary_action(label, disabled, click).key("device-approve")
        } else {
            chrome::secondary_action(label, disabled, click).key("device-refuse")
        }
    };
    Some(
        rune_theme_codenomad::card::Card::inset()
            .separate(Space::Xs)
            .child(section_header::heading(
                t("remoteControl.approval.title"),
                HeaderScale::Title,
            ))
            .child(text(&pending.device).literal_direction().wrap())
            .child(text(&last_seen(&pending.created_at)))
            .child(field)
            .child(
                layout::action_row()
                    .child(control(
                        true,
                        t("remoteControl.approval.approve"),
                        !ready || code.text.trim().len() != 6,
                    ))
                    .child(control(false, t("remoteControl.approval.refuse"), !ready)),
            )
            .build(),
    )
}

/// The selected server's requests. With the app's own one selected, those this window watches.
pub(super) fn shown<'a>(remote: &'a super::Remote, prefs: &'a Preferences) -> &'a Approval {
    if remote.server.is_local() {
        &prefs.device_approval
    } else {
        &remote.approval
    }
}

pub(super) fn inline_view<S: 'static>(
    remote: &super::Remote,
    shared: &Rc<RefCell<Preferences>>,
    access: fn(&mut S) -> Option<&mut super::Remote>,
    edit: fn(&mut S) -> &mut super::Remote,
) -> Vec<El> {
    let prefs = shared.borrow();
    let state = shown(remote, &prefs);
    if state.saved_name.is_some() {
        return Vec::new();
    }
    let Some(backend) = state.backend.as_ref() else {
        return Vec::new();
    };
    let mut items = Vec::new();
    if let Some(card) = pending_card(remote, &prefs, state, backend, shared, access, edit) {
        items.push(card);
    }
    if let Some(error) = state.error {
        items.push(rune_theme_codenomad::feedback::inline_error(t(
            error.message_key()
        )));
    }
    items
}

pub(super) fn view<S: 'static>(
    remote: &super::Remote,
    shared: &Rc<RefCell<Preferences>>,
    access: fn(&mut S) -> Option<&mut super::Remote>,
    edit: fn(&mut S) -> &mut super::Remote,
) -> Option<El> {
    let prefs = shared.borrow();
    let state = shown(remote, &prefs);
    let backend = state.backend.as_ref()?;
    let mut list = col()
        .full_width()
        .separate(Space::Sm)
        .children(
            state
                .saved_name
                .as_deref()
                .map(|name| text(name).literal_direction().text_role(TextRole::Title)),
        )
        .child(chrome::heading_with_icon(
            "shield-check",
            t("remoteControl.devices.title"),
        ));
    if let Some(card) = pending_card(remote, &prefs, state, backend, shared, access, edit) {
        list = list.child(card);
    }
    if let Some(snapshot) = &state.snapshot {
        for device in &snapshot.devices {
            let detail = device.approved_by.as_ref().map(|name| approved_by(name));
            list = list.child(
                rune_theme_codenomad::card::Card::inset()
                    .separate(Space::Xs)
                    .child(text(&device.name).literal_direction().wrap())
                    .maybe_child(detail.map(|line| text(&line).text_role(TextRole::Small).wrap()))
                    .build(),
            );
        }
    }
    if let Some(error) = state.error {
        list = list.child(rune_theme_codenomad::feedback::inline_error(t(
            error.message_key()
        )));
    }
    Some(chrome::card(list))
}

pub(super) fn approved_by(name: &str) -> String {
    t("remoteControl.approval.approvedBy").replace("{device}", name)
}
