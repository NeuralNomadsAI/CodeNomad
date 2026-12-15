use super::super::Preferences;
use crate::{history::Result, platform, strings::t};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::{BinaryValidation, OpenCodeStatus, validate_opencode_binary},
};
use rune::{El, TextEdit, col};
use rune_theme_codenomad::{
    Space, form_controls,
    layout::{self, Layout},
    settings as chrome,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

struct SubmitFlight {
    path: String,
    intent: u64,
    transport_epoch: u64,
    _cancel: Sender<()>,
    rx: Receiver<Result<BinaryValidation>>,
}

struct BgFlight {
    path: String,
    transport_epoch: u64,
    _cancel: Sender<()>,
    rx: Receiver<Result<BinaryValidation>>,
}

#[derive(Default)]
pub(super) struct State {
    authority: Option<String>,
    transport_epoch: Option<u64>,
    selection_intent: u64,
    custom_open: bool,
    custom_path: TextEdit,
    validation_error: Option<String>,
    versions: BTreeMap<String, String>,
    validated: BTreeSet<String>,
    bg_flight: Option<BgFlight>,
    submit_flight: Option<SubmitFlight>,
    last_selected: Option<String>,
    service_busy: bool,
}

impl State {
    fn busy(&self, prefs: &Preferences) -> bool {
        self.service_busy || prefs.opencode_install.busy()
    }

    pub(super) fn set_service_busy(&mut self, busy: bool) -> bool {
        if self.service_busy == busy {
            return false;
        }
        self.service_busy = busy;
        true
    }

    pub(super) fn binary_will_change(&self, prefs: &Preferences) -> bool {
        let current = prefs.opencode_binary();
        self.last_selected.is_some() && current.is_some() && current != self.last_selected
    }

    pub(super) fn poll(
        &mut self,
        prefs: &mut Preferences,
        wake: &rune::Waker,
        status: Option<&OpenCodeStatus>,
    ) -> (bool, bool) {
        let transport = prefs.opencode_transport_generation();
        let epoch = transport.as_ref().map(|(_, epoch)| *epoch);
        let backend = prefs
            .backend
            .as_ref()
            .filter(|_| prefs.can_retry())
            .cloned();
        let authority = backend.as_ref().map(|backend| backend.client_id.as_str());
        let mut changed = authority != self.authority.as_deref();
        if changed {
            *self = Self {
                authority: authority.map(str::to_owned),
                transport_epoch: epoch,
                ..Self::default()
            };
        } else if epoch != self.transport_epoch {
            self.transport_epoch = epoch;
            self.selection_intent = self.selection_intent.wrapping_add(1);
            self.bg_flight = None;
            self.submit_flight = None;
            changed = true;
        }
        let mut binary_changed = false;
        let current_selected = prefs.opencode_binary();
        if current_selected != self.last_selected {
            if self.last_selected.is_some() && current_selected.is_some() {
                binary_changed = true;
                self.selection_intent = self.selection_intent.wrapping_add(1);
                self.submit_flight = None;
            }
            self.last_selected = current_selected;
            changed = true;
        }
        for entry in prefs.opencode_binaries() {
            if let Some(version) = entry.version
                && !self.versions.contains_key(&entry.path)
            {
                self.versions.insert(entry.path, version);
                changed = true;
            }
        }
        if let Some((path, version)) = status.and_then(binary_version)
            && self.versions.get(path).map(String::as_str) != Some(version)
        {
            self.versions.insert(path.to_owned(), version.to_owned());
            self.validated.insert(path.to_owned());
            changed = true;
        }

        if self.busy(prefs) {
            if self.submit_flight.take().is_some() || self.bg_flight.take().is_some() {
                self.selection_intent = self.selection_intent.wrapping_add(1);
                changed = true;
            }
            return (changed, binary_changed);
        }

        let submit_done = self.submit_flight.as_ref().and_then(|flight| {
            flight.rx.try_recv().ok().map(|res| {
                (
                    flight.path.clone(),
                    flight.intent,
                    flight.transport_epoch,
                    res,
                )
            })
        });
        if let Some((path, intent, flight_epoch, result)) = submit_done {
            self.submit_flight = None;
            changed = true;
            if intent == self.selection_intent && Some(flight_epoch) == self.transport_epoch {
                match result {
                    Ok(validation) if validation.valid => {
                        self.validated.insert(path.clone());
                        if let Some(version) = &validation.version {
                            self.versions.insert(path.clone(), version.clone());
                        }
                        self.validation_error = None;
                        if !self.busy(prefs)
                            && prefs.opencode_binary_available()
                            && !prefs.opencode_binary_pending()
                            && prefs.select_opencode_binary(
                                &path,
                                validation.version,
                                platform::storage::unix_millis(),
                            )
                        {
                            self.custom_path = TextEdit::default();
                        }
                    }
                    Ok(validation) => {
                        self.validated.insert(path);
                        self.validation_error = Some(validation_message(&validation));
                    }
                    Err(_) => {
                        self.validation_error =
                            Some(t("settings.opencode.setup.actionFailed").into());
                    }
                }
            }
        }

        let bg_done = self.bg_flight.as_ref().and_then(|flight| {
            flight
                .rx
                .try_recv()
                .ok()
                .map(|res| (flight.path.clone(), flight.transport_epoch, res))
        });
        if let Some((path, flight_epoch, result)) = bg_done {
            self.bg_flight = None;
            changed = true;
            if Some(flight_epoch) == self.transport_epoch {
                self.validated.insert(path.clone());
                if let Ok(validation) = result
                    && validation.valid
                    && let Some(version) = validation.version
                {
                    self.versions.insert(path, version);
                }
            }
        }

        if let Some(backend) = backend
            && let Some(epoch) = self.transport_epoch
            && !self.busy(prefs)
            && self.bg_flight.is_none()
            && self.submit_flight.is_none()
            && prefs.opencode_binary_available()
        {
            let mut candidates = vec!["opencode2".to_owned()];
            for entry in prefs.opencode_binaries() {
                candidates.push(entry.path);
            }
            if let Some(next_path) = candidates
                .into_iter()
                .find(|path| !self.versions.contains_key(path) && !self.validated.contains(path))
            {
                let (out, rx) = bounded(1);
                let (cancel, cancelled) = bounded(1);
                let path = next_path.clone();
                let wake = wake.clone();
                self.bg_flight = Some(BgFlight {
                    path: next_path,
                    transport_epoch: epoch,
                    _cancel: cancel,
                    rx,
                });
                changed = true;
                platform::spawn(async move {
                    if let Some(result) = platform::reads::cancellable(
                        &cancelled,
                        validate_opencode_binary(&backend, &path),
                    )
                    .await
                        && out.send(result).await.is_ok()
                    {
                        wake();
                    }
                });
            }
        }

        (changed, binary_changed)
    }

    pub(super) fn select_saved(&mut self, prefs: &mut Preferences, path: &str) -> bool {
        if self.busy(prefs) {
            return false;
        }
        if !prefs.select_opencode_binary(path, None, platform::storage::unix_millis()) {
            return false;
        }
        self.selection_intent = self.selection_intent.wrapping_add(1);
        self.submit_flight = None;
        self.validation_error = None;
        true
    }

    pub(super) fn remove_saved(&mut self, prefs: &mut Preferences, path: &str) -> bool {
        if self.busy(prefs) {
            return false;
        }
        if !prefs.remove_opencode_binary(path) {
            return false;
        }
        self.selection_intent = self.selection_intent.wrapping_add(1);
        self.submit_flight = None;
        true
    }

    pub(super) fn submit_custom(&mut self, prefs: &Preferences, wake: Option<rune::Waker>) {
        if self.busy(prefs) || !prefs.opencode_binary_available() || prefs.opencode_binary_pending()
        {
            return;
        }
        let path = self.custom_path.text.trim().to_owned();
        if path.is_empty() {
            return;
        }
        if self.submit_flight.is_some()
            || self
                .bg_flight
                .as_ref()
                .is_some_and(|flight| flight.path == path)
        {
            self.validation_error =
                Some(t("opencodeBinarySelector.validation.alreadyValidating").into());
            return;
        }
        let (Some((_, epoch)), Some(backend), Some(wake)) = (
            prefs.opencode_transport_generation(),
            prefs.backend.clone(),
            wake,
        ) else {
            return;
        };
        self.validation_error = None;
        self.selection_intent = self.selection_intent.wrapping_add(1);
        let intent = self.selection_intent;
        let (out, rx) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        let target = path.clone();
        self.submit_flight = Some(SubmitFlight {
            path,
            intent,
            transport_epoch: epoch,
            _cancel: cancel,
            rx,
        });
        platform::spawn(async move {
            if let Some(result) = platform::reads::cancellable(
                &cancelled,
                validate_opencode_binary(&backend, &target),
            )
            .await
                && out.send(result).await.is_ok()
            {
                wake();
            }
        });
    }

    fn is_validating(&self, path: &str) -> bool {
        self.bg_flight
            .as_ref()
            .is_some_and(|flight| flight.path == path)
            || self
                .submit_flight
                .as_ref()
                .is_some_and(|flight| flight.path == path)
    }

    pub(super) fn view<S: 'static>(
        &self,
        prefs: &Preferences,
        shared: &Rc<RefCell<Preferences>>,
        status: Option<&OpenCodeStatus>,
        service_busy: bool,
        wake: Option<rune::Waker>,
        access: fn(&mut S) -> &mut super::Status,
    ) -> El {
        let disabled = service_busy
            || self.busy(prefs)
            || !prefs.opencode_binary_available()
            || prefs.opencode_binary_pending();
        let validating = self.bg_flight.is_some() || self.submit_flight.is_some();
        let selected = prefs
            .opencode_binary()
            .unwrap_or_else(|| "opencode2".into());
        let version = |path: &str| {
            status
                .and_then(binary_version)
                .filter(|(current, _)| *current == path)
                .map(|(_, version)| version)
                .or_else(|| self.versions.get(path).map(String::as_str))
        };

        let header = chrome::card_header(
            t("opencodeBinarySelector.title"),
            validating.then(|| t("opencodeBinarySelector.status.checkingVersions")),
        );

        let placeholder = rune_theme_codenomad::catalogue::format(
            crate::strings::locale(),
            "opencodeBinarySelector.customPath.placeholder",
            &[("name", "opencode2")],
        );
        let add_shared = shared.clone();
        let add_wake = wake.clone();
        let enter_shared = shared.clone();
        let enter_wake = wake;
        let can_add =
            !disabled && self.submit_flight.is_none() && !self.custom_path.text.trim().is_empty();
        let mut custom_body =
            col()
                .full_width()
                .separate(Space::Sm)
                .child(chrome::input_action_row(
                    form_controls::build_text_input(
                        layout::hinted_field(&self.custom_path, &placeholder)
                            .label(&placeholder)
                            .disabled(disabled || self.submit_flight.is_some())
                            .on_edit(move |s| &mut access(s).executable.custom_path),
                    )
                    .key("opencode-binary-path")
                    .on_key(move |s, event, tx| {
                        if event.key == rune::Key::Enter
                            && event.mods == rune::Mods::default()
                            && !tx.key_repeat()
                        {
                            let prefs = enter_shared.borrow();
                            access(s)
                                .executable
                                .submit_custom(&prefs, enter_wake.clone());
                            true
                        } else {
                            false
                        }
                    }),
                    chrome::primary_action(
                        t("opencodeBinarySelector.actions.add"),
                        !can_add,
                        move |s| {
                            let prefs = add_shared.borrow();
                            access(s).executable.submit_custom(&prefs, add_wake.clone());
                        },
                    )
                    .key("opencode-binary-add"),
                ));
        if let Some(error) = &self.validation_error {
            custom_body = custom_body.child(
                rune_theme_codenomad::feedback::inline_error(error)
                    .key("opencode-binary-validation-error"),
            );
        }

        let default_label = rune_theme_codenomad::catalogue::format(
            crate::strings::locale(),
            "opencodeBinarySelector.display.systemPath",
            &[("name", "opencode2")],
        );
        let mut items = vec![self.binary_row::<S>(
            shared,
            &default_label,
            "opencode2",
            true,
            selected == "opencode2",
            version("opencode2"),
            disabled,
            access,
        )];
        let saved = prefs.opencode_binaries();
        let missing = (selected != "opencode2"
            && !saved.iter().any(|entry| entry.path == selected))
        .then_some((selected.as_str(), None));
        for (path, saved_version) in saved
            .iter()
            .map(|entry| (entry.path.as_str(), entry.version.as_deref()))
            .chain(missing)
        {
            items.push(self.binary_row::<S>(
                shared,
                display_name(path),
                path,
                false,
                selected == path,
                version(path).or(saved_version),
                disabled,
                access,
            ));
        }
        let list = chrome::binary_list(items);

        let mut body = col()
            .full_width()
            .separate(Space::Sm)
            .child(
                chrome::disclosure(
                    t("opencodeBinarySelector.actions.chooseOther"),
                    self.custom_open,
                    custom_body,
                    move |s| {
                        let state = &mut access(s).executable;
                        state.custom_open = !state.custom_open;
                    },
                )
                .key("opencode-binary-other"),
            )
            .child(list);

        if let Some(error) = prefs.opencode_binary_failed() {
            let retry_shared = shared.clone();
            body = body.child(
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(error)))
                    .child(chrome::secondary_action(
                        t("sessionList.loadError.retry"),
                        !prefs.can_retry() || prefs.opencode_binary_pending(),
                        move |_: &mut S| retry_shared.borrow_mut().retry_opencode_binary(),
                    )),
            );
        }
        chrome::card(chrome::framed_panel(header, body))
    }

    #[allow(clippy::too_many_arguments)]
    fn binary_row<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        label: &str,
        path: &str,
        is_default: bool,
        selected: bool,
        version: Option<&str>,
        disabled: bool,
        access: fn(&mut S) -> &mut super::Status,
    ) -> El {
        let mut caption = String::new();
        if let Some(version) = version {
            caption.push_str(&rune_theme_codenomad::catalogue::format(
                crate::strings::locale(),
                "opencodeBinarySelector.versionLabel",
                &[("version", version)],
            ));
        }
        if self.is_validating(path) {
            if !caption.is_empty() {
                caption.push_str(" · ");
            }
            caption.push_str(t("opencodeBinarySelector.status.checking"));
        }
        let select_shared = shared.clone();
        let select_path = path.to_owned();
        let key = if is_default {
            "opencode-binary-default".to_owned()
        } else {
            format!("opencode-binary-item-{path}")
        };
        let remove = (!is_default).then(|| {
            let remove_shared = shared.clone();
            let remove_path = path.to_owned();
            (
                format!("opencode-binary-remove-{path}"),
                t("opencodeBinarySelector.actions.removeTitle"),
                move |s: &mut S| {
                    access(s)
                        .executable
                        .remove_saved(&mut remove_shared.borrow_mut(), &remove_path);
                },
            )
        });
        chrome::binary_row_item(
            label,
            (!is_default).then_some(path),
            (!caption.is_empty()).then_some(caption.as_str()),
            selected,
            disabled,
            key,
            move |s: &mut S| {
                if !selected {
                    access(s)
                        .executable
                        .select_saved(&mut select_shared.borrow_mut(), &select_path);
                }
            },
            remove,
        )
    }
}

fn binary_version(status: &OpenCodeStatus) -> Option<(&str, &str)> {
    let path = if status.has_installation_source {
        "opencode2"
    } else {
        status.binary_path.as_deref()?
    };
    Some((path, status.current.as_deref()?))
}

fn display_name(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(path)
}

fn validation_message(validation: &BinaryValidation) -> String {
    if validation.v2_required {
        t("opencodeBinarySelector.validation.v2Required").into()
    } else if let Some(error) = &validation.error {
        error.clone()
    } else {
        t("opencodeBinarySelector.validation.invalidBinary").into()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
