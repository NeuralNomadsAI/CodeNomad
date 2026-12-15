use super::{PendingSideCarOpen, SideCarsSection};
use crate::{
    settings::{ServerOwner, preferences::Preferences},
    strings::t,
};
use codenomad_client::sidecars::{self, PrefixMode};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, info_trigger,
    layout::{self, Layout},
    settings as chrome, web_preview as theme,
};
use std::{cell::RefCell, rc::Rc};

impl SideCarsSection {
    pub(in crate::settings) fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        local_request: bool,
        sidecars_allowed: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let derived = self
            .editing_id
            .clone()
            .or_else(|| sidecars::derive_id(&self.name.text))
            .unwrap_or_else(|| "your-sidecar".to_owned());
        let base_caption = format!("{}: /sidecars/{derived}", t("sidecars.basePath"));
        let current_binding = prefs
            .managed_backend()
            .filter(|backend| {
                !prefs.authentication_required()
                    && prefs.can_retry()
                    && !prefs.transport_lost()
                    && ServerOwner::backend_verified(backend)
                    && prefs.managed_sidecars().owner.as_deref() == Some(backend.client_id.as_str())
            })
            .map(|backend| {
                (
                    backend.clone(),
                    ServerOwner::from_backend(backend),
                    prefs.binding_epoch(),
                )
            });
        let form_writable = match (&self.form_binding, &current_binding) {
            (Some((draft_owner, draft_epoch)), Some((backend, _, cur_epoch))) => {
                *cur_epoch == *draft_epoch && draft_owner.verified_for_write(backend)
            }
            (None, Some(_)) => true,
            _ => false,
        };
        let busy = self.submitting || self.flight.is_some();
        let form_disabled = busy || !form_writable;
        let current_owner = current_binding
            .as_ref()
            .map(|(_, owner, epoch)| (owner.clone(), *epoch));

        let name_binding = current_owner.clone();
        let name_field = chrome::text_field(
            &self.name,
            "sidecars-form-name",
            t("sidecars.form.name"),
            "",
            false,
            form_disabled,
            move |s: &mut S| {
                let state = access(s);
                state.record_form_binding(name_binding.clone());
                state.form_error = None;
                &mut state.name
            },
        );
        let port_binding = current_owner.clone();
        let port_trimmed = self.port.text.trim();
        let port_invalid = !port_trimmed.is_empty()
            && port_trimmed
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .is_none();
        let port_field = chrome::number_text_field(
            &self.port,
            "sidecars-form-port",
            t("sidecars.form.port"),
            "3000",
            true,
            port_invalid,
            form_disabled,
            move |s: &mut S| {
                let state = access(s);
                state.record_form_binding(port_binding.clone());
                state.form_error = None;
                &mut state.port
            },
        );
        let protocol_options = [
            t("sidecars.form.protocol.https"),
            t("sidecars.form.protocol.http"),
        ];
        let protocol_shared = shared.clone();
        let protocol_binding = current_owner.clone();
        let protocol_control = chrome::segments(
            t("sidecars.form.protocol"),
            &protocol_options,
            Some(usize::from(self.insecure)),
            form_disabled,
            move |s: &mut S, idx| {
                let Some((owner, epoch)) = &protocol_binding else {
                    return;
                };
                if !Self::matches_owner(&protocol_shared.borrow(), owner, *epoch) {
                    return;
                }
                let state = access(s);
                if let Some((draft_owner, draft_epoch)) = &state.form_binding
                    && (*draft_epoch != *epoch || !draft_owner.same_server(owner))
                {
                    return;
                }
                state.record_form_binding(protocol_binding.clone());
                state.insecure = idx == 1;
            },
        )
        .key("sidecars-form-protocol");

        let prefix_options = [
            t("sidecars.form.prefixMode.strip"),
            t("sidecars.form.prefixMode.preserve"),
        ];
        let prefix_info = info_trigger::tip(
            t("sidecars.form.prefixMode"),
            t("sidecars.form.prefixMode.help"),
            self.prefix_help_open,
            move |s: &mut S| {
                let state = access(s);
                state.prefix_help_open = !state.prefix_help_open;
            },
        )
        .key("sidecars-prefix-help");
        let prefix_shared = shared.clone();
        let prefix_binding = current_owner.clone();
        let prefix_control = chrome::segments(
            t("sidecars.form.prefixMode"),
            &prefix_options,
            Some(usize::from(self.prefix_mode == PrefixMode::Preserve)),
            form_disabled,
            move |s: &mut S, idx| {
                let Some((owner, epoch)) = &prefix_binding else {
                    return;
                };
                if !Self::matches_owner(&prefix_shared.borrow(), owner, *epoch) {
                    return;
                }
                let state = access(s);
                if let Some((draft_owner, draft_epoch)) = &state.form_binding
                    && (*draft_epoch != *epoch || !draft_owner.same_server(owner))
                {
                    return;
                }
                state.record_form_binding(prefix_binding.clone());
                state.prefix_mode = if idx == 1 {
                    PrefixMode::Preserve
                } else {
                    PrefixMode::Strip
                };
            },
        )
        .key("sidecars-form-prefix-mode");

        let submit_shared = shared.clone();
        let submit_binding = current_owner;
        let submit_label = if self.editing_id.is_some() {
            t("folderSelection.servers.dialog.save")
        } else {
            t("sidecars.form.add")
        };
        let mut form_actions = layout::action_row().child(
            chrome::primary_action(
                submit_label,
                form_disabled || prefs.managed_sidecars().mutation_blocked(),
                move |s: &mut S| {
                    let prefs = submit_shared.borrow();
                    access(s).submit(&prefs, submit_binding.clone());
                },
            )
            .key("sidecars-form-submit"),
        );
        if self.editing_id.is_some() {
            form_actions = form_actions.child(
                layout::button(
                    t("folderSelection.servers.dialog.cancel"),
                    busy,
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
            form_body = form_body.child(rune_theme_codenomad::feedback::inline_error(error));
        }
        form_body = form_body.child(form_actions);

        // Configured SideCars list card
        let refresh_shared = shared.clone();
        let list_header = chrome::card_header_control(
            t("sidecars.settings.listTitle"),
            layout::button(
                t("sidecars.refresh"),
                prefs.managed_sidecars().loading(),
                move |_: &mut S| {
                    let mut prefs = refresh_shared.borrow_mut();
                    let backend = prefs.managed_backend().cloned();
                    let wake = prefs
                        .window_wake
                        .clone()
                        .or_else(|| prefs.main_wake.clone());
                    prefs.managed_sidecars_mut().ensure_loaded(
                        backend.as_ref(),
                        wake.as_ref(),
                        true,
                    );
                },
            )
            .key("sidecars-refresh"),
        );
        let mut list_body = col().full_width().separate(Space::Sm).child(list_header);
        if let Some(error) = self
            .action_error
            .as_deref()
            .or_else(|| prefs.managed_sidecars().error())
        {
            list_body = list_body.child(rune_theme_codenomad::feedback::inline_error(error));
        }

        let items = prefs.managed_sidecars().items();
        if prefs.managed_sidecars().loading() && items.is_empty() {
            list_body = list_body.child(rune_theme_codenomad::loading::card(t(
                "sidecars.picker.loading",
            )));
        } else if items.is_empty() {
            list_body = list_body.child(rune_theme_codenomad::feedback::empty_box(t(
                "sidecars.settings.empty",
            )));
        } else {
            let backend_base = prefs
                .backend
                .as_ref()
                .map(|b| b.base.clone())
                .unwrap_or_default();
            let row_binding = current_binding.clone();
            let host_revision = prefs.backend.as_ref().map(|b| {
                b.client
                    .preferences_revision(codenomad_client::settings::Owner::Server)
            });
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
                let open_binding = row_binding.clone();
                let preview_allowed = sidecars_allowed
                    || open_binding
                        .as_ref()
                        .is_some_and(|(backend, _, _)| backend.client.relayed());
                let open_preview_btn = layout::button(
                    t("sessionPreview.open.confirm"),
                    !preview_allowed || !running || row_busy || open_binding.is_none(),
                    move |_: &mut S| {
                        if !preview_allowed {
                            return;
                        }
                        let Some((row_backend, row_owner, row_epoch)) = &open_binding else {
                            return;
                        };
                        let mut prefs = open_shared.borrow_mut();
                        if !Self::matches_owner(&prefs, row_owner, *row_epoch)
                            || !row_owner.verified_for_write(row_backend)
                        {
                            return;
                        }
                        let main_wake = prefs.main_wake.clone();
                        prefs.managed_sidecars_mut().request_open(
                            PendingSideCarOpen {
                                sidecar: open_sidecar.clone(),
                                backend: row_backend.clone(),
                                owner: row_owner.clone(),
                                binding_epoch: *row_epoch,
                                drop_generation: row_backend.client.drop_generation(),
                                stream_drop_epoch: row_backend.client.stream_drop_epoch(),
                            },
                            main_wake.as_ref(),
                        );
                    },
                )
                .key(format!("sidecar-open-preview-{}", sidecar.id));

                let external_url = if !backend_base.is_empty() {
                    sidecar.shell_url(&backend_base)
                } else {
                    sidecar.direct_url()
                };
                let open_ext_shared = shared.clone();
                let open_ext_binding = row_binding.clone();
                let open_ext_btn = layout::button_tx(
                    t("remoteAccess.address.open"),
                    !sidecars_allowed || !running || row_busy || open_ext_binding.is_none(),
                    move |_: &mut S, tx| {
                        if !sidecars_allowed {
                            return;
                        }
                        let Some((row_backend, row_owner, row_epoch)) = &open_ext_binding else {
                            return;
                        };
                        let prefs = open_ext_shared.borrow();
                        if !Self::matches_owner(&prefs, row_owner, *row_epoch)
                            || prefs.sidecar_destination.is_some()
                            || !prefs.backend.as_ref().is_some_and(|host| {
                                host.client.same_connection(&row_backend.client)
                                    && Some(host.client.preferences_revision(
                                        codenomad_client::settings::Owner::Server,
                                    )) == host_revision
                            })
                        {
                            return;
                        }
                        let _ = tx.open_url(&external_url);
                    },
                )
                .key(format!("sidecar-open-external-{}", sidecar.id));

                let edit_item = sidecar.clone();
                let edit_shared = shared.clone();
                let edit_binding = row_binding
                    .as_ref()
                    .map(|(_, owner, epoch)| (owner.clone(), *epoch));
                let edit_btn = layout::button(
                    t("hotkeys.edit"),
                    row_busy || busy || edit_binding.is_none(),
                    move |s: &mut S| {
                        let Some((owner, epoch)) = &edit_binding else {
                            return;
                        };
                        let prefs = edit_shared.borrow();
                        if !Self::matches_owner(&prefs, owner, *epoch) {
                            return;
                        }
                        access(s).begin_edit(&edit_item, (owner.clone(), *epoch));
                    },
                )
                .key(format!("sidecar-edit-{}", sidecar.id));

                let delete_id = sidecar.id.clone();
                let delete_shared = shared.clone();
                let delete_binding = row_binding
                    .as_ref()
                    .map(|(_, owner, epoch)| (owner.clone(), *epoch));
                let delete_btn = layout::button(
                    t("settings.appearance.colorScheme.custom.delete"),
                    row_busy
                        || busy
                        || prefs.managed_sidecars().mutation_blocked()
                        || delete_binding.is_none(),
                    move |s: &mut S| {
                        let Some(expected) = delete_binding.clone() else {
                            return;
                        };
                        let prefs = delete_shared.borrow();
                        access(s).delete(&prefs, delete_id.clone(), expected);
                    },
                )
                .key(format!("sidecar-delete-{}", sidecar.id));

                let mut actions = vec![open_preview_btn];
                if prefs.sidecar_destination.is_none() {
                    actions.push(open_ext_btn);
                }
                actions.extend([edit_btn, delete_btn]);
                list_body = list_body.child(theme::sidecar_list_row(
                    format!("sidecar-row-{}", sidecar.id),
                    &sidecar.name,
                    &endpoint,
                    &base_detail,
                    status_label,
                    running,
                    actions,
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
            let info = info_trigger::tip(
                t("sidecars.directHttps.title"),
                t("sidecars.directHttps.info"),
                self.direct_https_help_open,
                move |s: &mut S| {
                    let state = access(s);
                    state.direct_https_help_open = !state.direct_https_help_open;
                },
            )
            .key("sidecars-direct-https-help");
            let switch = rune_theme_codenomad::selection_controls::Switch::new(
                t("sidecars.directHttps.title"),
                checked,
            )
            .disabled(pending || !prefs.can_retry())
            .on_toggle(move |_: &mut S| {
                toggle_shared
                    .borrow_mut()
                    .set_sidecars_over_direct_https(!checked);
            })
            .build()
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
