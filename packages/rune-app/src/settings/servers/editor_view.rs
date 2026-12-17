use super::super::preferences::Preferences;
use super::Servers;
use crate::strings::t;
use rune::{El, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole, form_controls, info_trigger,
    layout::{self, Layout},
    settings as chrome,
};

impl Servers {
    pub(super) fn view_editor<S: 'static>(
        &self,
        shared: &std::rc::Rc<std::cell::RefCell<Preferences>>,
        save_wake: Option<rune::Waker>,
        secret_entry_allowed: bool,
        interactive: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) {
        let editor = &self.editor;
        let dialog_title = t(if editor.original.is_some() {
            "folderSelection.remoteProject.edit"
        } else {
            "folderSelection.browseMenu.add"
        });
        let save_shared = shared.clone();
        let mut ssh_layers = Vec::new();
        let aliases = (!editor.aliases.is_empty()).then(|| {
            layout::combobox(
                "server-editor-ssh-aliases",
                t("rune.servers.sshAliases"),
                t("rune.servers.sshAliases"),
                &editor.ssh_aliases,
                &editor.aliases,
                move |s: &mut S| &mut access(s).editor.ssh_aliases,
            )
            .disabled(!interactive || self.busy)
            .on_choose(move |s, host, tx| {
                let editor = &mut access(s).editor;
                editor.ssh_host = TextEdit::new(host);
                editor.target_edited();
                tx.focus("server-editor-ssh", true);
            })
            .build_in(&mut ssh_layers)
        });
        let mut body = col()
            .full_width()
            .separate(Space::Sm)
            .child(
                col()
                    .full_width()
                    .separate(Space::Xxs)
                    .child(chrome::label_with_info(
                        text(t("settings.servers.dialog.url")).text_role(TextRole::Label),
                        info_trigger::tip(
                            t("settings.servers.dialog.url"),
                            t("folderSelection.servers.dialog.urlHint"),
                            editor.url_help_open,
                            move |s: &mut S| {
                                if !interactive {
                                    return;
                                }
                                let e = &mut access(s).editor;
                                let open = !e.url_help_open;
                                e.close_help();
                                e.url_help_open = open;
                            },
                        ),
                    ))
                    .child(
                        form_controls::build_text_input(
                            layout::hinted_literal_field(
                                &editor.base_url,
                                t("folderSelection.servers.dialog.urlPlaceholder"),
                            )
                            .label(t("settings.servers.dialog.url"))
                            .disabled(!interactive || self.busy)
                            .on_edit(move |s: &mut S| &mut access(s).editor.base_url)
                            .on_change(move |s, _| access(s).editor.target_edited()),
                        )
                        .key("server-editor-url"),
                    ),
            )
            .child(form_controls::labeled_field(
                t("settings.servers.dialog.name"),
                chrome::text_field(
                    &editor.name,
                    "server-editor-name",
                    t("settings.servers.dialog.name"),
                    t("folderSelection.servers.dialog.namePlaceholder"),
                    false,
                    !interactive || self.busy,
                    move |s: &mut S| &mut access(s).editor.name,
                ),
            ))
            .child(
                col()
                    .full_width()
                    .separate(Space::Xxs)
                    .child(chrome::label_with_info(
                        text(t("folderSelection.servers.dialog.sshHost"))
                            .text_role(TextRole::Label),
                        info_trigger::tip(
                            t("folderSelection.servers.dialog.sshHost"),
                            t("folderSelection.servers.dialog.sshHint"),
                            editor.ssh_help_open,
                            move |s: &mut S| {
                                if !interactive {
                                    return;
                                }
                                let e = &mut access(s).editor;
                                let open = !e.ssh_help_open;
                                e.close_help();
                                e.ssh_help_open = open;
                            },
                        ),
                    ))
                    .child(
                        form_controls::build_text_input(
                            layout::hinted_literal_field(
                                &editor.ssh_host,
                                t("folderSelection.servers.dialog.sshHost"),
                            )
                            .label(t("folderSelection.servers.dialog.sshHost"))
                            .disabled(!interactive || self.busy)
                            .on_edit(move |s: &mut S| &mut access(s).editor.ssh_host)
                            .on_change(move |s, _| access(s).editor.target_edited()),
                        )
                        .key("server-editor-ssh"),
                    )
                    .children(aliases),
            )
            .child(chrome::label_with_info(
                rune_theme_codenomad::selection_controls::Checkbox::setting_row(
                    t("folderSelection.browseMenu.skipTls"),
                    editor.skip_tls_verify,
                )
                .disabled(
                    !interactive
                        || self.busy
                        || editor
                            .original
                            .as_ref()
                            .is_some_and(|p| p.tls_pin.is_some()),
                )
                .on_toggle(move |s: &mut S| {
                    if !interactive {
                        return;
                    }
                    let e = &mut access(s).editor;
                    e.skip_tls_verify = !e.skip_tls_verify;
                    e.confirm_change = false;
                    e.error = None;
                })
                .build(),
                info_trigger::tip(
                    t("folderSelection.browseMenu.skipTls"),
                    t("settings.servers.dialog.skipTls"),
                    editor.tls_help_open,
                    move |s: &mut S| {
                        if !interactive {
                            return;
                        }
                        let e = &mut access(s).editor;
                        let open = !e.tls_help_open;
                        e.close_help();
                        e.tls_help_open = open;
                    },
                ),
            ));
        if editor.confirm_change {
            body = body.child(rune_theme_codenomad::feedback::inline_alert(t(
                "remoteRestore.confirmChange",
            )));
        }
        if let Some(err_key) = editor.error {
            body = body.child(rune_theme_codenomad::feedback::inline_error(t(err_key)));
        }
        body = body.child(rune_theme_codenomad::button::confirm_footer(
            chrome::secondary_action(
                t("folderSelection.servers.dialog.cancel"),
                !interactive || self.busy,
                move |s: &mut S| {
                    if !interactive {
                        return;
                    }
                    let servers = access(s);
                    if servers.editor.confirm_change {
                        servers.editor.confirm_change = false;
                    } else {
                        servers.dismiss_overlay();
                    }
                },
            ),
            chrome::primary_action(
                t("folderSelection.servers.dialog.save"),
                !interactive || self.busy,
                move |s: &mut S| {
                    if !interactive {
                        return;
                    }
                    let prefs = save_shared.borrow();
                    access(s).submit_editor(&prefs, secret_entry_allowed, save_wake.clone());
                },
            ),
        ));
        use rune_theme_codenomad::window_control::{CloseKind, close_button_with_disabled};
        let close_btn = close_button_with_disabled(
            CloseKind::Window,
            t("settings.providers.actions.close"),
            !interactive,
            move |s: &mut S, _| {
                if !interactive {
                    return;
                }
                access(s).dismiss_overlay();
            },
        )
        .key("server-editor-close");
        layers.push(chrome::modal_dialog(
            "server-editor-dialog",
            dialog_title,
            close_btn,
            body,
            Some(editor.return_focus.as_str()),
            move |s: &mut S, _| {
                if !interactive {
                    return;
                }
                access(s).dismiss_overlay();
            },
        ));
        layers.extend(ssh_layers);
    }
}
