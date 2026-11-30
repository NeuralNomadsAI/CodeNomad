//! Preferences -> SideCars: list, live status via SSE, add/edit/delete, open in preview or external.
use super::preferences::Preferences;
use crate::{platform, strings::t};
use codenomad_client::{
    Receiver, bounded,
    sidecars::{self, PrefixMode, SideCar, SideCarInput},
    transport::WorkspaceEvent,
};
use rune::{El, TextEdit, col};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    settings as chrome, web_preview as theme,
};
use std::{cell::RefCell, rc::Rc};

enum LoadOutcome {
    Loaded(Result<Vec<SideCar>, String>),
}

/// Shared live SideCars cache owned by `Preferences` so main window & Preferences window stay in sync.
#[derive(Default)]
pub(crate) struct SharedSideCars {
    owner: Option<String>,
    items: Vec<SideCar>,
    loading: bool,
    loaded: bool,
    parked: bool,
    error: Option<String>,
    flight: Option<(String, Receiver<LoadOutcome>)>,
    pending_open: Option<SideCar>,
}

impl SharedSideCars {
    pub(crate) fn items(&self) -> &[SideCar] {
        &self.items
    }

    pub(crate) fn loading(&self) -> bool {
        self.loading
    }

    pub(crate) fn loaded(&self) -> bool {
        self.loaded
    }

    pub(crate) fn parked(&self) -> bool {
        self.parked
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn request_open(&mut self, sidecar: SideCar, main_wake: Option<&rune::Waker>) {
        self.pending_open = Some(sidecar);
        if let Some(wake) = main_wake {
            wake();
        }
    }

    pub(crate) fn take_pending_open(&mut self) -> Option<SideCar> {
        self.pending_open.take()
    }

    pub(crate) fn reset_for_owner(&mut self, owner: Option<&str>) {
        if self.owner.as_deref() != owner
            || (owner.is_none()
                && (!self.items.is_empty()
                    || self.loaded
                    || self.parked
                    || self.error.is_some()
                    || self.flight.is_some()))
        {
            self.owner = owner.map(str::to_owned);
            self.items.clear();
            self.loading = false;
            self.loaded = false;
            self.parked = false;
            self.error = None;
            self.flight = None;
        }
    }

    pub(crate) fn upsert(&mut self, sidecar: SideCar) {
        if let Some(slot) = self.items.iter_mut().find(|item| item.id == sidecar.id) {
            *slot = sidecar;
        } else {
            self.items.push(sidecar);
        }
        self.items
            .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.items.retain(|item| item.id != id);
    }

    pub(crate) fn apply_event(&mut self, event: WorkspaceEvent) -> bool {
        if !self.loaded {
            return false;
        }
        match event {
            WorkspaceEvent::SidecarUpdated(sidecar) => {
                self.upsert(sidecar);
                true
            }
            WorkspaceEvent::SidecarRemoved { id } => {
                let before = self.items.len();
                self.remove(&id);
                self.items.len() != before
            }
            _ => false,
        }
    }

    pub(crate) fn ensure_loaded(
        &mut self,
        backend: Option<&crate::backend::Backend>,
        wake: Option<&rune::Waker>,
        force: bool,
    ) -> bool {
        let Some(backend) = backend else {
            self.reset_for_owner(None);
            return false;
        };
        self.reset_for_owner(Some(&backend.client_id));
        if self.flight.is_some() || ((self.loaded || self.parked) && !force) {
            return false;
        }
        self.loading = true;
        self.parked = false;
        self.error = None;
        let (out, rx) = bounded(1);
        let owner_id = backend.client_id.clone();
        self.flight = Some((owner_id, rx));
        let backend = backend.clone();
        let wake = wake.cloned();
        platform::spawn(async move {
            let result = sidecars::list(&backend).await.map_err(|e| e.to_string());
            let _ = out.send(LoadOutcome::Loaded(result)).await;
            if let Some(wake) = wake {
                wake();
            }
        });
        true
    }

    pub(crate) fn poll(&mut self, current_owner: Option<&str>) -> bool {
        let Some((flight_owner, rx)) = &self.flight else {
            return false;
        };
        let stale = current_owner != Some(flight_owner.as_str());
        match rx.try_recv() {
            Ok(LoadOutcome::Loaded(result)) => {
                self.flight = None;
                self.loading = false;
                if stale {
                    return true;
                }
                match result {
                    Ok(items) => {
                        self.items = items;
                        self.loaded = true;
                        self.parked = false;
                        self.error = None;
                    }
                    Err(err) => {
                        self.parked = true;
                        self.error = Some(err);
                    }
                }
                true
            }
            Err(codenomad_client::TryRecvError::Closed) => {
                self.flight = None;
                self.loading = false;
                if !stale {
                    self.parked = true;
                }
                true
            }
            Err(codenomad_client::TryRecvError::Empty) => false,
        }
    }

    #[cfg(test)]
    pub(crate) fn seed_for_test(&mut self, items: Vec<SideCar>) {
        self.items = items;
        self.loaded = true;
        self.loading = false;
        self.error = None;
    }
}

enum MutationOutcome {
    Saved(SideCar),
    Deleted(String),
    Failed { is_form: bool, message: String },
}

pub(super) struct SideCarsSection {
    name: TextEdit,
    port: TextEdit,
    insecure: bool,
    prefix_mode: PrefixMode,
    editing_id: Option<String>,
    prefix_help_open: bool,
    direct_https_help_open: bool,
    form_error: Option<String>,
    action_error: Option<String>,
    busy_id: Option<String>,
    submitting: bool,
    flight: Option<Receiver<MutationOutcome>>,
}

impl Default for SideCarsSection {
    fn default() -> Self {
        Self {
            name: TextEdit::new(""),
            port: TextEdit::new("3000"),
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            editing_id: None,
            prefix_help_open: false,
            direct_https_help_open: false,
            form_error: None,
            action_error: None,
            busy_id: None,
            submitting: false,
            flight: None,
        }
    }
}

impl SideCarsSection {
    pub(super) fn close(&mut self) {
        self.prefix_help_open = false;
        self.direct_https_help_open = false;
        self.editing_id = None;
        self.form_error = None;
        self.action_error = None;
    }

    fn reset_form(&mut self) {
        self.name = TextEdit::new("");
        self.port = TextEdit::new("3000");
        self.insecure = false;
        self.prefix_mode = PrefixMode::Strip;
        self.editing_id = None;
        self.form_error = None;
    }

    fn begin_edit(&mut self, sidecar: &SideCar) {
        self.editing_id = Some(sidecar.id.clone());
        self.name = TextEdit::new(&sidecar.name);
        self.port = TextEdit::new(&sidecar.port.to_string());
        self.insecure = sidecar.insecure;
        self.prefix_mode = sidecar.prefix_mode;
        self.form_error = None;
        self.action_error = None;
    }

    pub(super) fn poll(&mut self, prefs: &mut Preferences, active: bool) -> bool {
        let mut changed = false;
        if active {
            let wake = prefs
                .window_wake
                .clone()
                .or_else(|| prefs.main_wake.clone());
            let backend = prefs.sidecars_backend().cloned();
            changed |= prefs
                .sidecars
                .ensure_loaded(backend.as_ref(), wake.as_ref(), false);
        }
        if let Some(rx) = &self.flight {
            match rx.try_recv() {
                Ok(outcome) => {
                    self.flight = None;
                    self.submitting = false;
                    self.busy_id = None;
                    match outcome {
                        MutationOutcome::Saved(sidecar) => {
                            prefs.sidecars.upsert(sidecar);
                            self.reset_form();
                        }
                        MutationOutcome::Deleted(id) => {
                            prefs.sidecars.remove(&id);
                            if self.editing_id.as_deref() == Some(id.as_str()) {
                                self.reset_form();
                            }
                            self.action_error = None;
                        }
                        MutationOutcome::Failed { is_form, message } => {
                            if is_form {
                                self.form_error = Some(message);
                            } else {
                                self.action_error = Some(message);
                            }
                        }
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.flight = None;
                    self.submitting = false;
                    self.busy_id = None;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        changed
    }

    fn submit(&mut self, prefs: &Preferences) {
        if self.submitting || self.flight.is_some() {
            return;
        }
        let name = self.name.text.trim().to_owned();
        let port = self.port.text.trim().parse::<u16>().ok().filter(|p| *p > 0);
        if name.is_empty()
            || port.is_none()
            || (self.editing_id.is_none() && sidecars::derive_id(&name).is_none())
        {
            self.form_error = Some(t("sidecars.form.validation").to_owned());
            return;
        }
        let Some(backend) = prefs.backend.clone() else {
            self.form_error = Some(t("rune.connect_error").to_owned());
            return;
        };
        let input = SideCarInput {
            name,
            port: port.unwrap(),
            insecure: self.insecure,
            prefix_mode: self.prefix_mode,
        };
        let edit_id = self.editing_id.clone();
        self.submitting = true;
        self.form_error = None;
        let (out, rx) = bounded(1);
        self.flight = Some(rx);
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        platform::spawn(async move {
            let outcome = match edit_id {
                Some(id) => match sidecars::update(&backend, &id, &input).await {
                    Ok(sidecar) => MutationOutcome::Saved(sidecar),
                    Err(err) => MutationOutcome::Failed {
                        is_form: true,
                        message: err.to_string(),
                    },
                },
                None => match sidecars::create(&backend, &input).await {
                    Ok(sidecar) => MutationOutcome::Saved(sidecar),
                    Err(err) => MutationOutcome::Failed {
                        is_form: true,
                        message: err.to_string(),
                    },
                },
            };
            let _ = out.send(outcome).await;
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    fn delete(&mut self, prefs: &Preferences, id: String) {
        if self.flight.is_some() {
            return;
        }
        let Some(backend) = prefs.backend.clone() else {
            self.action_error = Some(t("rune.connect_error").to_owned());
            return;
        };
        self.busy_id = Some(id.clone());
        self.action_error = None;
        let (out, rx) = bounded(1);
        self.flight = Some(rx);
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        platform::spawn(async move {
            let outcome = match sidecars::delete(&backend, &id).await {
                Ok(()) => MutationOutcome::Deleted(id),
                Err(err) => MutationOutcome::Failed {
                    is_form: false,
                    message: err.to_string(),
                },
            };
            let _ = out.send(outcome).await;
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    pub(super) fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        local_request: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let derived = self
            .editing_id
            .clone()
            .or_else(|| sidecars::derive_id(&self.name.text))
            .unwrap_or_else(|| "your-sidecar".to_owned());
        let base_caption = format!("{}: /sidecars/{derived}", t("sidecars.basePath"));
        let disabled = self.submitting || self.flight.is_some();

        let name_field = chrome::text_field(
            &self.name,
            "sidecars-form-name",
            t("sidecars.form.name"),
            "",
            false,
            disabled,
            move |s: &mut S| {
                let state = access(s);
                state.form_error = None;
                &mut state.name
            },
        );
        let port_field = chrome::text_field(
            &self.port,
            "sidecars-form-port",
            t("sidecars.form.port"),
            "3000",
            true,
            disabled,
            move |s: &mut S| {
                let state = access(s);
                state.form_error = None;
                &mut state.port
            },
        );
        let protocol_options = [
            t("sidecars.form.protocol.https"),
            t("sidecars.form.protocol.http"),
        ];
        let protocol_control = chrome::segments(
            t("sidecars.form.protocol"),
            &protocol_options,
            Some(usize::from(self.insecure)),
            disabled,
            move |s: &mut S, idx| {
                access(s).insecure = idx == 1;
            },
        )
        .key("sidecars-form-protocol");

        let prefix_options = [
            t("sidecars.form.prefixMode.strip"),
            t("sidecars.form.prefixMode.preserve"),
        ];
        let prefix_info = chrome::info_tip(
            t("sidecars.form.prefixMode"),
            t("sidecars.form.prefixMode.help"),
            self.prefix_help_open,
            move |s: &mut S| {
                let state = access(s);
                state.prefix_help_open = !state.prefix_help_open;
            },
        )
        .key("sidecars-prefix-help");
        let prefix_control = chrome::segments(
            t("sidecars.form.prefixMode"),
            &prefix_options,
            Some(usize::from(self.prefix_mode == PrefixMode::Preserve)),
            disabled,
            move |s: &mut S, idx| {
                access(s).prefix_mode = if idx == 1 {
                    PrefixMode::Preserve
                } else {
                    PrefixMode::Strip
                };
            },
        )
        .key("sidecars-form-prefix-mode");

        let submit_shared = shared.clone();
        let submit_label = if self.editing_id.is_some() {
            t("folderSelection.servers.dialog.save")
        } else {
            t("sidecars.form.add")
        };
        let mut form_actions = layout::action_row().child(
            chrome::primary_action(submit_label, disabled, move |s: &mut S| {
                let prefs = submit_shared.borrow();
                access(s).submit(&prefs);
            })
            .key("sidecars-form-submit"),
        );
        if self.editing_id.is_some() {
            form_actions = form_actions.child(
                layout::button(
                    t("folderSelection.servers.dialog.cancel"),
                    disabled,
                    move |s: &mut S| {
                        access(s).reset_form();
                    },
                )
                .key("sidecars-form-cancel"),
            );
        }

        let mut form_body = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::card_header(
                t("settings.section.sidecars.title"),
                Some(t("settings.scope.server")),
            ))
            .child(chrome::field_row(t("sidecars.form.name"), None, name_field))
            .child(theme::sidecar_caption(&base_caption))
            .child(chrome::field_row(t("sidecars.form.port"), None, port_field))
            .child(theme::sidecar_caption("127.0.0.1"))
            .child(chrome::setting_row(
                t("sidecars.form.protocol"),
                protocol_control,
            ))
            .child(chrome::setting_row_with_info(
                t("sidecars.form.prefixMode"),
                Some(prefix_info),
                prefix_control,
            ));
        if let Some(error) = self.form_error.as_deref() {
            form_body = form_body.child(theme::sidecar_error(error));
        }
        form_body = form_body.child(form_actions);

        // Configured SideCars list card
        let refresh_shared = shared.clone();
        let list_header = chrome::card_header_control(
            t("sidecars.settings.listTitle"),
            layout::button(
                t("sidecars.refresh"),
                prefs.sidecars.loading(),
                move |_: &mut S| {
                    let mut prefs = refresh_shared.borrow_mut();
                    let backend = prefs.sidecars_backend().cloned();
                    let wake = prefs
                        .window_wake
                        .clone()
                        .or_else(|| prefs.main_wake.clone());
                    prefs
                        .sidecars
                        .ensure_loaded(backend.as_ref(), wake.as_ref(), true);
                },
            )
            .key("sidecars-refresh"),
        );
        let mut list_body = col().full_width().separate(Space::Sm).child(list_header);
        if let Some(error) = self
            .action_error
            .as_deref()
            .or_else(|| prefs.sidecars.error())
        {
            list_body = list_body.child(theme::sidecar_error(error));
        }

        let items = prefs.sidecars.items();
        if prefs.sidecars.loading() && items.is_empty() {
            list_body = list_body.child(chrome::empty_box(t("sidecars.picker.loading")));
        } else if items.is_empty() {
            list_body = list_body.child(chrome::empty_box(t("sidecars.settings.empty")));
        } else {
            let backend_base = prefs
                .backend
                .as_ref()
                .map(|b| b.base.clone())
                .unwrap_or_default();
            for sidecar in items {
                let scheme = if sidecar.insecure { "http" } else { "https" };
                let endpoint = format!("{scheme}://127.0.0.1:{}", sidecar.port);
                let prefix_label = t(if sidecar.prefix_mode == PrefixMode::Preserve {
                    "sidecars.form.prefixMode.preserve"
                } else {
                    "sidecars.form.prefixMode.strip"
                });
                let base_detail = format!(
                    "{}: /sidecars/{} · {prefix_label}",
                    t("sidecars.basePath"),
                    sidecar.id
                );
                let running = sidecar.status.is_running();
                let status_label = t(if running {
                    "sidecars.status.running"
                } else {
                    "sidecars.status.stopped"
                });
                let row_busy = self.busy_id.as_deref() == Some(sidecar.id.as_str());

                let open_sidecar = sidecar.clone();
                let open_shared = shared.clone();
                let open_preview_btn = layout::button(
                    t("sessionPreview.open.confirm"),
                    !running || row_busy,
                    move |_: &mut S| {
                        let mut prefs = open_shared.borrow_mut();
                        let main_wake = prefs.main_wake.clone();
                        prefs
                            .sidecars
                            .request_open(open_sidecar.clone(), main_wake.as_ref());
                    },
                )
                .key(format!("sidecar-open-preview-{}", sidecar.id));

                let external_url = if !backend_base.is_empty() {
                    sidecar.shell_url(&backend_base)
                } else {
                    sidecar.direct_url()
                };
                let open_ext_btn = layout::button_tx(
                    t("remoteAccess.address.open"),
                    !running || row_busy,
                    move |_: &mut S, tx| {
                        if !super::refuse_external_activation() {
                            let _ = tx.open_url(&external_url);
                        }
                    },
                )
                .key(format!("sidecar-open-external-{}", sidecar.id));

                let edit_item = sidecar.clone();
                let edit_btn =
                    layout::button(t("hotkeys.edit"), row_busy || disabled, move |s: &mut S| {
                        access(s).begin_edit(&edit_item);
                    })
                    .key(format!("sidecar-edit-{}", sidecar.id));

                let delete_id = sidecar.id.clone();
                let delete_shared = shared.clone();
                let delete_btn = layout::button(
                    t("settings.appearance.colorScheme.custom.delete"),
                    row_busy || disabled,
                    move |s: &mut S| {
                        let prefs = delete_shared.borrow();
                        access(s).delete(&prefs, delete_id.clone());
                    },
                )
                .key(format!("sidecar-delete-{}", sidecar.id));

                list_body = list_body.child(theme::sidecar_list_row(
                    format!("sidecar-row-{}", sidecar.id),
                    &sidecar.name,
                    &endpoint,
                    &base_detail,
                    status_label,
                    running,
                    vec![open_preview_btn, open_ext_btn, edit_btn, delete_btn],
                ));
            }
        }

        let mut stack = col()
            .full_width()
            .separate(Space::Md)
            .child(chrome::card(form_body))
            .child(chrome::card(list_body));

        if local_request {
            let checked = prefs.sidecars_over_direct_https();
            let pending = prefs.sidecars_over_direct_https_pending();
            let toggle_shared = shared.clone();
            let info = chrome::info_tip(
                t("sidecars.directHttps.title"),
                t("sidecars.directHttps.info"),
                self.direct_https_help_open,
                move |s: &mut S| {
                    let state = access(s);
                    state.direct_https_help_open = !state.direct_https_help_open;
                },
            )
            .key("sidecars-direct-https-help");
            let switch = chrome::setting_switch(
                t("sidecars.directHttps.title"),
                checked,
                pending || !prefs.can_retry(),
                move |_: &mut S| {
                    toggle_shared
                        .borrow_mut()
                        .set_sidecars_over_direct_https(!checked);
                },
            )
            .key("sidecars-direct-https-switch");
            stack = stack.child(chrome::card(chrome::setting_row_with_info(
                t("sidecars.directHttps.title"),
                Some(info),
                switch,
            )));
        }

        stack
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::with_locale;
    use codenomad_client::sidecars::SideCarStatus;
    use rune::{Env, Runtime};

    struct Harness {
        section: SideCarsSection,
        shared: Rc<RefCell<Preferences>>,
    }

    #[test]
    fn sidecars_section_renders_list_edit_mode_and_sse_updates() {
        let prefs = Rc::new(RefCell::new(Preferences::default()));
        prefs.borrow_mut().sidecars.seed_for_test(vec![SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: true,
            prefix_mode: PrefixMode::Preserve,
            status: SideCarStatus::Running,
            created_at: "t".into(),
            updated_at: "t".into(),
        }]);
        let mut rt = Runtime::new(
            Harness {
                section: SideCarsSection::default(),
                shared: prefs.clone(),
            },
            |harness, cx| {
                layout::render(cx, |_| {
                    with_locale("en", || {
                        harness
                            .section
                            .view(&harness.shared, true, |h: &mut Harness| &mut h.section)
                    })
                })
            },
            (920.0, 720.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Docs"), "{tree}");
        assert!(tree.contains("Running"), "{tree}");
        assert!(rt.find("sidecar-open-preview-docs").is_some());
        assert!(rt.find("sidecar-edit-docs").is_some());
        assert!(rt.find("sidecar-delete-docs").is_some());
        assert!(rt.find("sidecars-direct-https-switch").is_some());

        // Clicking Edit populates the form with existing values.
        let edit_btn = rt.find("sidecar-edit-docs").unwrap();
        rt.pointer_down(edit_btn.0, edit_btn.1);
        rt.pointer_up(edit_btn.0, edit_btn.1);
        rt.frame(0.02);
        assert_eq!(rt.state.section.editing_id.as_deref(), Some("docs"));
        assert_eq!(rt.state.section.name.text, "Docs");
        assert_eq!(rt.state.section.port.text, "4000");
        assert!(rt.state.section.insecure);
        assert_eq!(rt.state.section.prefix_mode, PrefixMode::Preserve);

        // SSE SidecarRemoved cleans up the list immediately.
        rt.update(|harness, tx| {
            harness
                .shared
                .borrow_mut()
                .sidecars
                .apply_event(WorkspaceEvent::SidecarRemoved { id: "docs".into() });
            tx.instant();
        });
        rt.frame(0.04);
        assert!(rt.find("sidecar-row-docs").is_none());
    }

    #[test]
    fn sse_event_before_initial_load_never_marks_sidecars_loaded() {
        let mut cache = SharedSideCars::default();
        assert!(!cache.loaded());
        let changed = cache.apply_event(WorkspaceEvent::SidecarUpdated(SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Running,
            created_at: "t".into(),
            updated_at: "t".into(),
        }));
        assert!(!changed);
        assert!(!cache.loaded());
        assert!(cache.items().is_empty());
    }

    #[test]
    fn ensure_loaded_parks_after_error_until_forced_or_reset() {
        let mut cache = SharedSideCars::default();
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        // Simulate a completed failed fetch for this owner.
        cache.owner = Some(backend.client_id.clone());
        cache.parked = true;
        cache.error = Some("HTTP 500".into());

        assert!(
            !cache.ensure_loaded(Some(&backend), None, false),
            "non-forced ensure_loaded must park after a failed load instead of spinning"
        );
        assert!(cache.flight.is_none());
        assert_eq!(cache.error(), Some("HTTP 500"));

        // Dropping the backend (e.g. auth loss or disconnect) resets cached error and items.
        cache.items.push(SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Running,
            created_at: "t".into(),
            updated_at: "t".into(),
        });
        assert!(!cache.ensure_loaded(None, None, false));
        assert!(cache.items().is_empty());
        assert!(cache.error().is_none());
        assert!(!cache.loaded());
        assert!(!cache.parked());

        // Preferences::poll with authentication_required or unattested backend never starts a fetch
        // or ping-pongs with Home's ensure_sidecars_loaded.
        let mut prefs = Preferences::default();
        prefs.backend = Some(backend);
        prefs.require_authentication();
        assert!(prefs.sidecars_backend().is_none());
        let mut section = SideCarsSection::default();
        assert!(
            !section.poll(&mut prefs, true),
            "Preferences SideCarsSection::poll must not fetch while authentication_required is true"
        );
        assert!(prefs.sidecars.flight.is_none());
    }
}
