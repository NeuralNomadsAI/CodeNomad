use super::super::preferences::{Owner, Preferences};
use super::Servers;
use crate::strings::t;
use codenomad_client::settings::servers::display_name;
use rune::{El, col};
use rune_theme_codenomad::{
    Space, form_controls,
    layout::{self, Layout},
    settings as chrome,
};

impl Servers {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::settings) fn view<S: 'static>(
        &self,
        shared: &std::rc::Rc<std::cell::RefCell<Preferences>>,
        usable: bool,
        manageable: bool,
        secret_entry_allowed: bool,
        selection_available: bool,
        interactive: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        #[cfg(any(test, feature = "test-support"))]
        let manageable = manageable || self.fixture_manageable;
        #[cfg(any(test, feature = "test-support"))]
        let usable = usable || self.fixture_manageable;
        if !usable {
            return col().full_width();
        }
        let prefs = shared.borrow();
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        let state_loaded = prefs.saved(Owner::State).is_some();
        #[cfg(any(test, feature = "test-support"))]
        let selection_available = selection_available || self.fixture_manageable;
        let can_open = selection_available && Self::can_open(&prefs, interactive);
        let list = prefs.remote_servers();
        drop(prefs);

        let mut content = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::heading_with_icon(
                "server",
                t("folderSelection.servers.title"),
            ));

        if manageable {
            let add_shared = shared.clone();
            let ssh_shared = shared.clone();
            let add_wake = wake.clone();
            let can_mutate = interactive && state_loaded && !self.busy;
            let can_submit = can_mutate && !self.add_input.text.trim().is_empty();
            let label = t("folderSelection.browseMenu.addField");
            let mut add_bar = chrome::input_with_actions(
                form_controls::build_text_input(
                    layout::hinted_literal_field(&self.add_input, label)
                        .label(label)
                        .disabled(!can_mutate)
                        .on_edit(move |s: &mut S| &mut access(s).add_input)
                        .on_change(move |s, _| access(s).clear_add_error()),
                )
                .key("servers-add-input"),
                [
                    chrome::server_action_icon_button(
                        "plus",
                        t("folderSelection.browseMenu.add"),
                        !can_submit,
                        move |s: &mut S| {
                            if !interactive {
                                return;
                            }
                            let prefs = add_shared.borrow();
                            access(s).submit_inline(&prefs, secret_entry_allowed, add_wake.clone());
                        },
                    )
                    .key("servers-add-submit"),
                    chrome::server_action_icon_button(
                        "terminal",
                        t("settings.servers.addSsh"),
                        !can_mutate,
                        move |s: &mut S| {
                            if !interactive {
                                return;
                            }
                            access(s).open_editor(None, &ssh_shared.borrow());
                        },
                    )
                    .key("servers-add-ssh"),
                ],
            );

            let enter_shared = shared.clone();
            let enter_wake = wake.clone();
            add_bar = add_bar.on_key(move |s: &mut S, event, tx| {
                if interactive
                    && event.mods == rune::Mods::default()
                    && event.key == rune::Key::Enter
                    && !tx.key_repeat()
                    && tx.focused() == Some("servers-add-input")
                {
                    let prefs = enter_shared.borrow();
                    access(s).submit_inline(&prefs, secret_entry_allowed, enter_wake.clone());
                    return true;
                }
                false
            });
            content = content.child(add_bar);

            if let Some(err_key) = self.add_error {
                let message = match &self.add_error_server {
                    Some(name) => format!("{name} · {}", t(err_key)),
                    None => t(err_key).to_owned(),
                };
                content = content.child(rune_theme_codenomad::feedback::inline_error(&message));
            }
            if self.tls_failed_for.is_some() {
                content = content.child(
                    rune_theme_codenomad::selection_controls::Checkbox::setting_row(
                        t("folderSelection.browseMenu.skipTls"),
                        self.add_skip_tls,
                    )
                    .disabled(!can_mutate)
                    .on_toggle(move |s: &mut S| {
                        if !interactive {
                            return;
                        }
                        let servers = access(s);
                        servers.add_skip_tls = !servers.add_skip_tls;
                    })
                    .build(),
                );
            }
        }

        if let Some(err_key) = self.row_error {
            content = content.child(rune_theme_codenomad::feedback::inline_error(t(err_key)));
        }

        if let Some(target) = &self.confirm_remove {
            let target_title = display_name(target, &list);
            let prompt =
                t("folderSelection.remoteProject.removeConfirm").replace("{name}", &target_title);
            let remove_profile = target.clone();
            let remove_shared = shared.clone();
            let remove_wake = wake.clone();
            content = content.child(
                rune_theme_codenomad::window_frame::InlineConfirm::new(
                    "server-confirm-remove",
                    prompt,
                )
                .heading(rune_theme_codenomad::window_frame::InlineConfirmHeading::Alert)
                .busy(self.busy || !interactive)
                .click_outside(false)
                .cancel(
                    t("folderSelection.servers.dialog.cancel"),
                    move |s: &mut S| access(s).confirm_remove = None,
                )
                .confirm_danger(t("folderSelection.servers.remove"), move |s: &mut S| {
                    if !interactive {
                        return;
                    }
                    let prefs = remove_shared.borrow();
                    access(s).remove_server(remove_profile.clone(), &prefs, remove_wake.clone());
                })
                .confirm_disabled(!state_loaded)
                .build(),
            );
        }

        if list.is_empty() {
            content = content.child(rune_theme_codenomad::feedback::empty_box(t(
                "folderSelection.servers.empty.title",
            )));
        } else {
            let mut rows = Vec::with_capacity(list.len());
            for server in &list {
                let title = display_name(server, &list);
                let open_label = format!("{}: {title}", t("settings.servers.open"));
                let open_shared = shared.clone();
                let open_profile = server.clone();
                let mut actions = vec![
                    chrome::server_action_icon_button(
                        "external-link",
                        &open_label,
                        !can_open,
                        move |s: &mut S| {
                            if can_open {
                                access(s).open(
                                    &mut open_shared.borrow_mut(),
                                    open_profile.clone(),
                                    secret_entry_allowed,
                                );
                            }
                        },
                    )
                    .key(format!("server-open-{}", server.id)),
                ];
                if manageable {
                    let edit_label =
                        format!("{}: {title}", t("folderSelection.remoteProject.edit"));
                    let edit_profile = server.clone();
                    let edit_shared = shared.clone();
                    actions.push(
                        chrome::server_action_icon_button(
                            "pencil",
                            &edit_label,
                            !interactive || !state_loaded || self.busy,
                            move |s: &mut S| {
                                if !interactive {
                                    return;
                                }
                                access(s).open_editor(Some(&edit_profile), &edit_shared.borrow());
                            },
                        )
                        .key(format!("server-edit-{}", server.id)),
                    );
                    let remove_label = format!("{}: {title}", t("folderSelection.servers.remove"));
                    let remove_profile = server.clone();
                    actions.push(
                        chrome::server_action_icon_button(
                            "trash-2",
                            &remove_label,
                            !interactive || !state_loaded || self.busy,
                            move |s: &mut S| {
                                if !interactive {
                                    return;
                                }
                                let servers = access(s);
                                if !servers.busy {
                                    servers.confirm_remove = Some(remove_profile.clone());
                                }
                            },
                        )
                        .key(format!("server-remove-{}", server.id)),
                    );
                }
                rows.push(chrome::server_row(
                    format!("remote-server-{}", server.id),
                    &title,
                    &server.base_url,
                    actions,
                ));
            }
            content = content.child(chrome::divided_rows(rows));
        }

        if self.editor_open {
            self.view_editor(
                shared,
                wake,
                secret_entry_allowed,
                interactive,
                layers,
                access,
            );
        }

        chrome::card(content)
    }
}
