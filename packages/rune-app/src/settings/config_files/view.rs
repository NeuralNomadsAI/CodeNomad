use super::Editor;
use crate::{settings::Preferences, strings::t};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    settings as chrome,
};

impl Editor {
    pub fn view<S: 'static>(
        &self,
        layers: &mut Vec<El>,
        shared: &std::rc::Rc<std::cell::RefCell<Preferences>>,
        edit: fn(&mut S) -> &mut Editor,
    ) -> El {
        let prefs = shared.borrow();
        let readable = prefs.can_retry()
            && !prefs.transport_lost()
            && self.active_backend(&prefs).is_some_and(|backend| {
                self.owner
                    .as_ref()
                    .is_some_and(|owner| owner.verified_for_write(backend))
            });
        let writable = self.can_write(&prefs);
        drop(prefs);
        let waiting =
            self.busy() || self.read.is_some() || (self.goal.is_some() && self.notice.is_none());
        let files = self.files.as_deref().unwrap_or_default();
        let file_labels: Vec<String> = files
            .iter()
            .map(|file| format!("{} — {}", file.label, file.path))
            .collect();
        let file_refs: Vec<&str> = file_labels.iter().map(String::as_str).collect();
        let mut view = col().full_width().separate(Space::Sm);
        if files.is_empty() && !waiting && self.notice.is_none() {
            view = view.child(text(t("settings.configFiles.empty")).text_role(TextRole::Small));
        }
        if !files.is_empty() {
            let current_label = self.active.and_then(|i| file_refs.get(i).copied());
            let labels_for_choose = file_labels.clone();
            let picker_open = self.picker_open && !(waiting || !readable);
            let shared_choose = shared.clone();
            let file_picker = chrome::build_picker(
                chrome::full_picker(
                    "config-files-selector",
                    t("settings.configFiles.selector.label"),
                    &file_refs,
                )
                .current(current_label)
                .disabled(waiting || !readable)
                .open(picker_open)
                .on_toggle(move |s: &mut S| {
                    let editor = edit(s);
                    editor.picker_open = !editor.picker_open;
                })
                .on_close(move |s: &mut S| {
                    edit(s).picker_open = false;
                })
                .on_choose(move |s: &mut S, chosen, _| {
                    let editor = edit(s);
                    editor.picker_open = false;
                    if let Some(index) = labels_for_choose.iter().position(|lbl| lbl == chosen)
                        && editor.active != Some(index)
                    {
                        editor.choose_with_prefs(index, &mut shared_choose.borrow_mut());
                    }
                }),
                layers,
            );
            let shared_save = shared.clone();
            let too_large = self.too_large_to_save();
            let save_disabled =
                self.active.is_none() || waiting || !writable || !self.dirty() || too_large;
            let active_index = self.active;
            let save_btn = chrome::tool_icon_button(
                "save",
                t("settings.configFiles.actions.save"),
                save_disabled,
                move |s: &mut S, _| edit(s).save(&shared_save.borrow()),
            )
            .key("config-files-save");
            let reload_btn = chrome::tool_icon_button(
                "reload",
                t("settings.configFiles.actions.reload"),
                active_index.is_none() || waiting || !readable,
                move |s: &mut S, _| {
                    if let Some(index) = active_index {
                        edit(s).choose(index);
                    }
                },
            )
            .key("config-files-reload");
            let status_el = self.active.and_then(|_| {
                if too_large {
                    return Some(rune_theme_codenomad::feedback::inline_error(t(
                        "filesPanel.saveTooLarge",
                    )));
                }
                (self.dirty() || !self.exists).then(|| {
                    text(t(if self.dirty() {
                        "settings.configFiles.state.unsaved"
                    } else {
                        "settings.configFiles.state.notCreated"
                    }))
                    .text_role(TextRole::Small)
                    .role("status")
                })
            });
            view = view.child(chrome::config_files_toolbar(
                file_picker,
                status_el,
                save_btn,
                reload_btn,
            ));
        }
        if self.active.is_some() {
            view = view
                .child(
                    chrome::code_editor(
                        &self.draft,
                        t("settings.configFiles.title"),
                        "",
                        waiting
                            || !(writable || self.conflict && readable)
                            || self.confirm.is_some(),
                        move |s| &mut edit(s).draft,
                        move |s, _| {
                            let editor = edit(s);
                            editor.saved_notice = false;
                            editor.diagnose();
                        },
                    )
                    .key("config-files-editor"),
                )
                .children(self.syntax_line.map(|line| {
                    text(t("settings.configFiles.syntaxLine").replace("{line}", &line.to_string()))
                        .text_role(TextRole::Small)
                        .role("status")
                }));
        }
        if let Some(key) = self.notice {
            let notice = if self.conflict || key.contains(".errors.") {
                rune_theme_codenomad::feedback::inline_error(t(key))
            } else {
                text(t(key)).text_role(TextRole::Small).role("status")
            };
            let retry = if self.reverify {
                Some(layout::button(
                    t("sessionList.loadError.retry"),
                    waiting || !readable,
                    move |s| {
                        edit(s).notice = None;
                    },
                ))
            } else if key == "settings.configFiles.errors.loadList" || self.active.is_none() {
                let shared_retry = shared.clone();
                Some(layout::button(
                    t("sessionList.loadError.retry"),
                    waiting,
                    move |s| {
                        let editor = edit(s);
                        editor.notice = None;
                        editor.goal = editor
                            .files
                            .as_ref()
                            .and_then(|list| editor.default_index(list, &shared_retry.borrow()));
                    },
                ))
            } else {
                None
            };
            view = view.child(if let Some(retry) = retry {
                layout::action_row().child(notice).child(retry)
            } else {
                notice
            });
        } else if self.saved_notice {
            view = view.child(
                text(t("settings.configFiles.toast.saveSuccess"))
                    .text_role(TextRole::Small)
                    .role("status"),
            );
        }
        if let Some(index) = self.confirm {
            let shared_confirm = shared.clone();
            layers.push(confirm_discard(move |s, accept, _| {
                let editor = edit(s);
                if editor.confirm.take() == Some(index) && accept {
                    editor.remember_selection(index, &mut shared_confirm.borrow_mut());
                    editor.reload(index);
                }
            }));
        }
        chrome::card(view)
    }
}

pub(in crate::settings) fn confirm_discard<S: 'static>(
    decide: impl Fn(&mut S, bool, &mut rune::Tx) + 'static,
) -> El {
    layout::confirmation_danger(
        t("settings.configFiles.confirmDiscard.message"),
        t("settings.configFiles.confirmDiscard.cancelLabel"),
        t("settings.configFiles.confirmDiscard.confirmLabel"),
        decide,
    )
}
