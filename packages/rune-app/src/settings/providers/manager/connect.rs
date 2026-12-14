use super::{AuthFlightOutcome, AuthHandover, AuthStage, ConnectFlow, Manager};
#[cfg(target_arch = "wasm32")]
use crate::strings::t;
use crate::{
    backend::Backend,
    platform,
    settings::providers::{Catalog, form},
};
use codenomad_client::settings::provider_auth::{
    self, AuthMethod, FormField, FormFieldKind, initial_form_answers, is_field_complete,
    is_http_url,
};
use rune::{TextEdit, Tx};
use serde_json::Value;
use std::collections::BTreeMap;

impl Manager {
    pub(in crate::settings::providers) fn open_connect_modal(
        &mut self,
        provider_id: String,
        return_focus: Option<String>,
        tx: &mut Tx,
    ) {
        if self.any_account_busy() || self.location_stale() {
            return;
        }
        let methods = self.methods_for(&provider_id);
        if methods.is_empty() {
            return;
        }
        self.cancel_remote_attempt();
        self.open_picker = None;
        self.auth_flight = None;
        self.poll_flight = None;
        self.external_link.clear();
        self.external_link_key = None;
        self.oauth_link.clear();
        self.oauth_launch_tracked = false;
        self.op_counter = self.op_counter.wrapping_add(1);
        let focus_target = tx.focused().map(str::to_owned).or(return_focus);
        self.connect = Some(ConnectFlow::new(
            provider_id,
            methods,
            focus_target,
            self.op_counter,
        ));
        tx.focus("provider-auth-close", tx.focus_visible());
    }

    pub(in crate::settings::providers) fn close_connect_modal(&mut self, tx: &mut Tx) {
        self.cancel_remote_attempt();
        self.open_picker = None;
        self.auth_flight = None;
        self.poll_flight = None;
        self.external_link.clear();
        self.external_link_key = None;
        self.oauth_link.clear();
        self.oauth_launch_tracked = false;
        if let Some(mut flow) = self.connect.take() {
            flow.wipe_secrets();
            if let Some(key) = flow.return_focus.take() {
                tx.return_focus(key, tx.focus_visible());
            }
        }
    }

    pub(in crate::settings::providers) fn select_method(&mut self, index: usize) {
        let Some(flow) = &mut self.connect else {
            return;
        };
        if flow.method_index == index
            || !matches!(flow.stage, AuthStage::Prompts | AuthStage::Error)
        {
            return;
        }
        let Some(method) = flow.methods.get(index) else {
            return;
        };
        let form_answers = initial_form_answers(method.form());
        let form_edits = seed_form_edits(method.form(), &form_answers);
        flow.method_index = index;
        flow.pending_submit = false;
        flow.wipe_secrets();
        flow.form_answers = form_answers;
        flow.form_edits = form_edits;
        flow.form_touched.clear();
        flow.oauth = None;
        flow.command_attempt = None;
        flow.command_status = None;
        flow.stage = AuthStage::Prompts;
        flow.error = None;
        flow.launch_blocked = false;
        flow.link_copied = false;
        flow.next_poll_at = None;
        self.external_link.clear();
        self.external_link_key = None;
    }

    pub(in crate::settings::providers) fn connect_api_key_mut(&mut self) -> &mut TextEdit {
        if let Some(flow) = &mut self.connect {
            &mut flow.api_key
        } else {
            self.fallback_edit = TextEdit::new("");
            &mut self.fallback_edit
        }
    }

    pub(in crate::settings::providers) fn connect_oauth_code_mut(&mut self) -> &mut TextEdit {
        if let Some(flow) = &mut self.connect {
            &mut flow.oauth_code
        } else {
            self.fallback_edit = TextEdit::new("");
            &mut self.fallback_edit
        }
    }

    pub(in crate::settings::providers) fn form_text_edit(&self, key: &str) -> &TextEdit {
        self.connect
            .as_ref()
            .and_then(|f| f.form_edits.get(key))
            .unwrap_or(&self.fallback_edit)
    }

    pub(in crate::settings::providers) fn form_text_edit_mut(
        &mut self,
        key: &str,
    ) -> &mut TextEdit {
        if let Some(flow) = &mut self.connect {
            flow.form_touched.insert(key.to_owned());
            flow.form_edits
                .entry(key.to_owned())
                .or_insert_with(|| TextEdit::new(""))
        } else {
            self.fallback_edit = TextEdit::new("");
            &mut self.fallback_edit
        }
    }

    pub(in crate::settings::providers) fn set_form_value(
        &mut self,
        key: &str,
        value: Option<Value>,
    ) {
        if let Some(flow) = &mut self.connect {
            match value {
                Some(v) => {
                    flow.form_answers.insert(key.to_owned(), v);
                }
                None => {
                    flow.form_answers.remove(key);
                }
            }
        }
    }

    pub(in crate::settings::providers) fn toggle_multiselect_option(
        &mut self,
        key: &str,
        option: &str,
    ) {
        if let Some(flow) = &mut self.connect {
            let mut items: Vec<String> = flow
                .form_answers
                .get(key)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(pos) = items.iter().position(|v| v == option) {
                items.remove(pos);
            } else {
                items.push(option.to_owned());
            }
            flow.form_answers
                .insert(key.to_owned(), serde_json::json!(items));
        }
    }

    pub(in crate::settings::providers) fn can_submit_auth(&self) -> bool {
        let Some(flow) = &self.connect else {
            return false;
        };
        if !matches!(flow.stage, AuthStage::Prompts | AuthStage::Error)
            || self.auth_flight.is_some()
            || self.location_stale()
        {
            return false;
        }
        let Some(method) = flow.selected_method() else {
            return false;
        };
        let answers = form::effective_answers(
            method.form(),
            &flow.form_answers,
            &flow.form_edits,
            &flow.form_touched,
        );
        let form_ok = method
            .form()
            .iter()
            .all(|field| is_field_complete(field, &answers));
        if !form_ok {
            return false;
        }
        match method {
            AuthMethod::Key { .. } => !flow.api_key.text.trim().is_empty(),
            AuthMethod::OAuth { .. } | AuthMethod::Command { .. } | AuthMethod::External { .. } => {
                true
            }
        }
    }

    pub(in crate::settings::providers) fn request_submit_auth(&mut self) {
        if self.can_submit_auth()
            && let Some(flow) = &mut self.connect
        {
            #[cfg(target_arch = "wasm32")]
            if matches!(flow.selected_method(), Some(AuthMethod::OAuth { .. })) {
                flow.close_pending_popup();
                flow.pending_popup = reserve_oauth_popup();
            }
            flow.pending_submit = true;
        }
    }

    pub(in crate::settings::providers) fn request_submit_oauth_code(&mut self) {
        if !self.location_stale()
            && let Some(flow) = &mut self.connect
            && flow.stage == AuthStage::Code
            && !flow.oauth_code.text.trim().is_empty()
            && self.auth_flight.is_none()
        {
            flow.pending_code_submit = true;
        }
    }

    pub(in crate::settings::providers) fn cancel_active_attempt(&mut self) {
        self.cancel_remote_attempt();
        self.auth_flight = None;
        self.poll_flight = None;
        self.oauth_link.clear();
        self.oauth_launch_tracked = false;
        if let Some(flow) = &mut self.connect {
            flow.stage = AuthStage::Prompts;
            flow.oauth = None;
            flow.command_attempt = None;
            flow.command_status = None;
            flow.oauth_code = TextEdit::new("");
            flow.error = None;
            flow.launch_blocked = false;
            flow.link_copied = false;
            flow.next_poll_at = None;
            flow.pending_submit = false;
            flow.pending_code_submit = false;
            flow.pending_url_launch = false;
        }
    }

    pub(in crate::settings::providers) fn external_link_failed(&self, key: &str) -> bool {
        self.external_link_key.as_deref() == Some(key) && self.external_link.failed()
    }

    pub(in crate::settings::providers) fn open_external_link<S: 'static>(
        &mut self,
        key: &str,
        url: &str,
        tx: &mut Tx,
        access: fn(&mut S) -> &mut Catalog,
    ) {
        if !is_http_url(url) {
            return;
        }
        self.external_link_key = Some(key.to_owned());
        self.external_link.open(url, tx, move |s: &mut S| {
            Some(&mut access(s).manager.external_link)
        });
    }

    pub(in crate::settings::providers) fn open_oauth_url<S: 'static>(
        &mut self,
        url: &str,
        tx: &mut Tx,
        access: fn(&mut S) -> &mut Catalog,
    ) {
        if !is_http_url(url) {
            if let Some(flow) = &mut self.connect {
                flow.launch_blocked = true;
            }
            return;
        }
        if let Some(flow) = &mut self.connect {
            flow.launch_blocked = false;
        }
        self.oauth_launch_tracked = true;
        self.oauth_link.open(url, tx, move |s: &mut S| {
            Some(&mut access(s).manager.oauth_link)
        });
    }

    pub(in crate::settings::providers) fn copy_oauth_link(&mut self, url: &str, tx: &mut Tx) {
        if !is_http_url(url) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            tx.copy(url);
            if let Some(flow) = &mut self.connect {
                flow.link_copied = true;
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = tx;
            if let Some(flow) = &mut self.connect {
                flow.link_copied = false;
                self.pending_copy = Some(url.to_owned());
            }
        }
    }

    pub(super) fn cancel_remote_attempt(&mut self) {
        let context = self.connect.as_ref().and_then(|flow| {
            Some((
                flow.active_backend.clone()?,
                flow.active_workspace.clone()?,
                flow.active_directory.clone()?,
                flow.provider_id.clone(),
            ))
        });
        if let Some((_, cancel_tx, handover)) = self.auth_flight.take() {
            drop(cancel_tx);
            let taken = std::mem::replace(&mut *handover.lock().unwrap(), AuthHandover::Cancelled);
            if matches!(taken, AuthHandover::Ready(AuthFlightOutcome::Done)) {
                return;
            }
            if let (
                Some((backend, workspace, directory, provider_id)),
                AuthHandover::Ready(outcome),
            ) = (context.clone(), taken)
            {
                spawn_cancel_outcome(backend, workspace, directory, provider_id, outcome);
            }
        }
        self.poll_flight = None;
        #[cfg(target_arch = "wasm32")]
        {
            self.pending_copy = None;
            self.copy_flight = None;
        }
        if let Some(flow) = &mut self.connect {
            flow.close_pending_popup();
        }
        let Some((backend, workspace, directory, provider_id)) = context else {
            return;
        };
        let Some(flow) = &self.connect else {
            return;
        };
        if let Some(auth) = &flow.oauth {
            spawn_oauth_cancel(
                backend,
                workspace,
                directory,
                provider_id,
                auth.attempt_id.clone(),
            );
        } else if let Some(attempt_id) = &flow.command_attempt {
            spawn_command_cancel(
                backend,
                workspace,
                directory,
                provider_id,
                attempt_id.clone(),
            );
        }
    }
}

pub(super) fn seed_form_edits(
    fields: &[FormField],
    answers: &BTreeMap<String, Value>,
) -> BTreeMap<String, TextEdit> {
    let mut edits = BTreeMap::new();
    for field in fields {
        let initial = match &field.kind {
            FormFieldKind::String {
                options, custom, ..
            } if options.is_empty() || *custom => answers
                .get(&field.key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            FormFieldKind::Number { .. } => answers
                .get(&field.key)
                .map(|v| v.to_string())
                .unwrap_or_default(),
            FormFieldKind::Multiselect {
                options,
                custom: true,
                ..
            } => {
                let option_values: Vec<&str> = options.iter().map(|o| o.value.as_str()).collect();
                answers
                    .get(&field.key)
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .filter(|s| !option_values.contains(s))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default()
            }
            _ => continue,
        };
        edits.insert(field.key.clone(), TextEdit::new(initial));
    }
    edits
}

fn spawn_oauth_cancel(
    backend: Backend,
    workspace: String,
    directory: String,
    provider_id: String,
    attempt_id: String,
) {
    platform::spawn(async move {
        provider_auth::oauth_cancel(&backend, &workspace, &directory, &provider_id, &attempt_id)
            .await;
    });
}

fn spawn_command_cancel(
    backend: Backend,
    workspace: String,
    directory: String,
    provider_id: String,
    attempt_id: String,
) {
    platform::spawn(async move {
        provider_auth::command_cancel(&backend, &workspace, &directory, &provider_id, &attempt_id)
            .await;
    });
}

fn spawn_cancel_outcome(
    backend: Backend,
    workspace: String,
    directory: String,
    provider_id: String,
    outcome: AuthFlightOutcome,
) {
    match outcome {
        AuthFlightOutcome::OAuthStarted(auth) => {
            spawn_oauth_cancel(backend, workspace, directory, provider_id, auth.attempt_id);
        }
        AuthFlightOutcome::CommandStarted(attempt_id) => {
            spawn_command_cancel(backend, workspace, directory, provider_id, attempt_id);
        }
        AuthFlightOutcome::Done | AuthFlightOutcome::Failed(_) => {}
    }
}

#[cfg(target_arch = "wasm32")]
fn reserve_oauth_popup() -> Option<web_sys::Window> {
    let window = web_sys::window()?;
    let popup = window
        .open_with_url_and_target("", "_blank")
        .ok()
        .flatten()?;
    let _ = popup.set_opener(&wasm_bindgen::JsValue::NULL);
    if let Some(doc) = popup.document() {
        doc.set_title(t("settings.providers.oauth.popup.loadingTitle"));
        if let Some(body) = doc.body() {
            body.set_text_content(Some(t("settings.providers.oauth.popup.loadingBody")));
        }
    }
    Some(popup)
}
