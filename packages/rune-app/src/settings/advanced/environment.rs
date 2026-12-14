use super::{Preferences, t};
use rune::{El, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole, field_kit, info_trigger,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
pub(in crate::settings) struct Editor {
    owner: Option<String>,
    open: bool,
    help: crate::settings::ExternalLink,
    selected: Option<String>,
    name: TextEdit,
    value: TextEdit,
    unmasked: bool,
    mask_changed: bool,
    reveal: bool,
    submitted: bool,
}

impl Editor {
    pub fn poll(&mut self, prefs: &mut Preferences, visible: bool) -> bool {
        prefs.show_environment(visible);
        let owner = prefs
            .backend
            .as_ref()
            .filter(|_| prefs.can_retry())
            .map(|b| b.client_id.as_str());
        if owner != self.owner.as_deref() {
            *self = Self {
                owner: owner.map(str::to_owned),
                ..Self::default()
            };
            return true;
        }
        if self.submitted && !prefs.environment_pending() && !prefs.environment_failed() {
            self.reset_fields();
            return true;
        }
        false
    }

    fn reset_fields(&mut self) {
        self.submitted = false;
        self.selected = None;
        self.name = TextEdit::default();
        self.value = TextEdit::default();
        self.unmasked = false;
        self.mask_changed = false;
        self.reveal = false;
    }

    fn ready(&self, prefs: &Preferences) -> bool {
        self.open
            && (!self.submitted || prefs.environment_failed())
            && prefs.environment_ready()
            && prefs
                .backend
                .as_ref()
                .is_some_and(|b| Some(&b.client_id) == self.owner.as_ref())
    }

    fn save(&mut self, prefs: &mut Preferences, remove: bool) {
        let name = self
            .selected
            .as_deref()
            .unwrap_or_else(|| self.name.text.trim());
        if !self.ready(prefs)
            || !valid_name(name)
            || (remove && self.selected.is_none())
            || (!remove && !valid_value(&self.value.text))
        {
            return;
        }
        let value = (!remove).then(|| self.value.text.clone());
        let mask = if remove {
            Some(false)
        } else if !self.unmasked {
            // Whenever "Mask value" is ON, always assert the mask so a concurrent deletion can
            // never recreate the secret in plaintext.
            Some(true)
        } else if self.mask_changed {
            Some(false)
        } else {
            None
        };
        self.submitted = prefs.stage_environment(name.to_owned(), value, mask);
    }

    pub fn view<S: 'static>(
        &self,
        prefs: &Preferences,
        shared: &Rc<RefCell<Preferences>>,
        edit: fn(&mut S) -> &mut Self,
    ) -> El {
        let document = prefs.environment_document();
        let values = document.and_then(|doc| doc["environmentVariables"].as_object());
        let count = values.map_or(0, |vars| vars.len());
        let title = t("advancedSettings.environmentVariables.title");
        let count = t(if count == 1 {
            "envEditor.count.one"
        } else {
            "envEditor.count.other"
        })
        .replace("{count}", &count.to_string());
        let help = t("advancedSettings.environmentVariables.subtitle");
        let mut body = col().full_width().separate(Space::Sm);
        if self.open {
            let ready = self.ready(prefs);
            let name = t("envEditor.fields.name.placeholder");
            let value = t("envEditor.fields.value.placeholder");
            let save = shared.clone();
            let remove = shared.clone();
            let existing_buttons: Vec<El> = values
                .into_iter()
                .flat_map(|vars| vars.keys())
                .filter(|key| valid_name(key))
                .map(|key| {
                    let is_selected = self.selected.as_deref() == Some(key.as_str());
                    let label = key.clone();
                    let key = key.clone();
                    let shared = shared.clone();
                    let select = move |s: &mut S| {
                        let editor = edit(s);
                        let prefs = shared.borrow();
                        let Some(doc) = prefs
                            .environment_document()
                            .filter(|_| editor.ready(&prefs))
                        else {
                            return;
                        };
                        let Some(value) = doc["environmentVariables"].get(&key) else {
                            return;
                        };
                        let masked = super::super::preferences::env_var_is_masked(doc, &key);
                        editor.reset_fields();
                        editor.name = TextEdit::new(&key);
                        editor.value = match value {
                            serde_json::Value::String(text) => TextEdit::new(text),
                            _ => TextEdit::new(&value.to_string()),
                        };
                        editor.unmasked = !masked;
                        editor.reveal = !masked;
                        editor.selected = Some(key.clone());
                    };
                    let btn = if is_selected {
                        chrome::primary_action(&label, !ready, select)
                    } else {
                        chrome::secondary_action(&label, !ready, select)
                    };
                    btn.checked(is_selected)
                        .key(format!("environment-var-{label}"))
                })
                .collect();
            if !existing_buttons.is_empty() {
                body = body.child(layout::action_row().children(existing_buttons));
            }
            let name_label = if self.selected.is_some() {
                t("envEditor.fields.name.readOnlyTitle")
            } else {
                name
            };
            let field = layout::hinted_field(&self.value, value)
                .label(value)
                .secure()
                .autofill(rune::Autofill::Off)
                .revealed(self.reveal)
                .disabled(!ready)
                .on_edit(move |s| &mut edit(s).value)
                .on_change(move |s, _| edit(s).submitted = false);
            let mask_title = t("advancedSettings.environmentVariables.maskValue");
            body = body
                .child(
                    col()
                        .full_width()
                        .separate(Space::Xs)
                        .child(text(name_label).text_role(TextRole::Label))
                        .child(
                            layout::hinted_field(&self.name, name)
                                .label(name_label)
                                .disabled(!ready || self.selected.is_some())
                                .on_edit(move |s| &mut edit(s).name)
                                .on_change(move |s, _| edit(s).submitted = false)
                                .build(&field_kit(layout::dark()))
                                .key("environment-name"),
                        ),
                )
                .child(
                    col()
                        .full_width()
                        .separate(Space::Xs)
                        .child(text(value).text_role(TextRole::Label))
                        .child(
                            field
                                .build(&field_kit(layout::dark()))
                                .key("environment-value"),
                        ),
                )
                .child(chrome::setting_row(
                    mask_title,
                    rune_theme_codenomad::selection_controls::Switch::new(
                        mask_title,
                        !self.unmasked,
                    )
                    .disabled(!ready || !prefs.supports_atomic_settings_patches())
                    .on_toggle(move |s| {
                        let editor = edit(s);
                        editor.submitted = false;
                        editor.unmasked = !editor.unmasked;
                        editor.mask_changed = true;
                    })
                    .build(),
                ))
                .child(
                    layout::action_row()
                        .child(chrome::primary_action(
                            t(if self.selected.is_some() {
                                "settings.configFiles.actions.save"
                            } else {
                                "envEditor.actions.add.title"
                            }),
                            !ready
                                || (!prefs.supports_atomic_settings_patches()
                                    && (self.selected.is_none()
                                        || self.mask_changed
                                        || !self.unmasked))
                                || !valid_name(self.name.text.trim())
                                || !valid_value(&self.value.text),
                            move |s| edit(s).save(&mut save.borrow_mut(), false),
                        ))
                        .child(layout::button(
                            t(if self.reveal {
                                "envEditor.fields.secure.disabled"
                            } else {
                                "envEditor.fields.secure.enabled"
                            }),
                            !ready,
                            move |s| {
                                let editor = edit(s);
                                editor.reveal = !editor.reveal;
                            },
                        ))
                        .children(self.selected.is_some().then(|| {
                            layout::danger_button(
                                t("envEditor.actions.remove.title"),
                                !ready || !prefs.supports_atomic_settings_patches(),
                                move |s| edit(s).save(&mut remove.borrow_mut(), true),
                            )
                            .key("environment-remove")
                        }))
                        .children(self.selected.is_some().then(|| {
                            layout::button(t("envEditor.actions.add.title"), !ready, move |s| {
                                edit(s).reset_fields()
                            })
                        })),
                );
            if prefs.environment_failed() && (self.submitted || !prefs.environment_ready()) {
                let shared = shared.clone();
                body = body.child(
                    layout::action_row()
                        .child(rune_theme_codenomad::feedback::inline_error(t(
                            "settings.preferenceSaveFailed",
                        )))
                        .child(layout::button(
                            t("sessionList.loadError.retry"),
                            false,
                            move |s| shared.borrow_mut().refresh_environment(edit(s).submitted),
                        )),
                );
            } else if document.is_none() {
                body = body.child(
                    text(t("rune.loading"))
                        .text_role(TextRole::Small)
                        .role("status"),
                );
            }
        }
        let url = format!(
            "https://codenomad.neuralnomadsai.org/{}/opencode.html#session-environment",
            crate::strings::locale()
        );
        let info = info_trigger::link(title, help, move |s: &mut S, tx| {
            edit(s)
                .help
                .open(&url, tx, move |s| Some(&mut edit(s).help));
        })
        .key("environment-variables-info");
        let help_failed = self
            .help
            .failed()
            .then(|| rune_theme_codenomad::feedback::inline_error(t("commands.openHelp.failed")));
        chrome::card(
            col()
                .full_width()
                .children([chrome::disclosure_with_meta(
                    title,
                    Some(&count),
                    Some(info),
                    Some(chrome::server_scope_badge(t("settings.scope.server"))),
                    self.open,
                    body,
                    move |s| {
                        let editor = edit(s);
                        editor.open = !editor.open;
                        editor.reveal = false;
                    },
                )
                .description(help)])
                .children(help_failed),
        )
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 256 && !name.contains('=') && !name.contains(char::is_control)
}

fn valid_value(value: &str) -> bool {
    value.len() <= 64 * 1024 && !value.contains('\0')
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn audit_prefs_migrated_numeric_environment_entry_can_be_removed() {
    let mut prefs = Preferences::default();
    prefs.fixture_config("http://127.0.0.1:9/", serde_json::json!({}));
    let backend = prefs.backend.as_ref().unwrap();
    backend.client.observe_atomic_settings_patches(true);
    let editor = Editor {
        open: true,
        owner: Some(backend.client_id.clone()),
        ..Editor::default()
    };
    prefs.fixture_server(serde_json::json!({"environmentVariables":{"COUNT":12}}));
    assert!(editor.ready(&prefs));
    type State = (Editor, Rc<RefCell<Preferences>>);
    let mut rt = rune::Runtime::new(
        (editor, Rc::new(RefCell::new(prefs))),
        |(editor, shared), cx| {
            chrome::render(cx, true, None, |_| {
                editor.view(&shared.borrow(), shared, |s: &mut State| &mut s.0)
            })
        },
        (720.0, 640.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("environment-var-COUNT").is_some());
    rt.update(|_, tx| tx.focus("environment-var-COUNT", true));
    rt.frame(0.02);
    rt.key(rune::Key::Enter.into());
    rt.frame(0.02);
    assert!(rt.find("environment-remove").is_some());
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn audit_prefs_remove_does_not_validate_the_discarded_environment_value() {
    let mut prefs = Preferences::default();
    prefs.fixture_config("http://127.0.0.1:9/", serde_json::json!({}));
    prefs.fixture_server(serde_json::json!({"environmentVariables":{"LANG":"en"}}));
    let backend = prefs.backend.as_ref().unwrap();
    backend.client.observe_atomic_settings_patches(true);
    let mut editor = Editor {
        open: true,
        owner: Some(backend.client_id.clone()),
        selected: Some("LANG".into()),
        name: TextEdit::new("LANG"),
        value: TextEdit::new(&"x".repeat(64 * 1024 + 1)),
        ..Editor::default()
    };
    assert!(editor.ready(&prefs));
    editor.save(&mut prefs, true);
    assert!(
        prefs.environment_pending(),
        "Remove should stage deletion by name"
    );
}
