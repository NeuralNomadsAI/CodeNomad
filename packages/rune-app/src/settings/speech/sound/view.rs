//! The Voice group under Models, Web search and Images, and its connect or edit dialog.
use super::super::{Card, Picker, Speech};
use super::{Field, Form, Removal, connected, fixed};
use crate::{
    settings::{preferences::Preferences, providers},
    strings::t,
};
use codenomad_client::settings::speech::{SoundKey, SoundProvider};
use rune::{El, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole, chip, form_controls,
    layout::{self, Layout},
    settings as chrome,
    window_control::{CloseKind, close_button},
    window_frame::{InlineConfirm, InlineConfirmHeading},
};
use std::{cell::RefCell, rc::Rc};

impl Speech {
    pub(in crate::settings) fn sound_view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let mut body = col().full_width().separate(Space::Sm);
        if self.sound.open {
            body = self.sound_body(body, shared, active, layers, access);
            if let Some(form) = &self.sound.form {
                layers.push(self.provider_dialog(shared, form, active, access));
            }
        }
        chrome::card(chrome::disclosure(
            t("settings.nav.voice"),
            self.sound.open,
            body,
            move |s: &mut S| {
                let sp = access(s);
                sp.sound.open = !sp.sound.open;
            },
        ))
        .key("providers-sound")
    }

    fn sound_body<S: 'static>(
        &self,
        mut body: El,
        shared: &Rc<RefCell<Preferences>>,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let failed = self.cap_failed() || prefs.speech_server_failed();
        let disabled = !active || !prefs.speech_server_ready();
        // While the dialog is open, it shows its own save's failure.
        if failed || self.sound.form.is_none() && self.save_failed(&prefs, Card::Sound) {
            let retry = shared.clone();
            body = body.child(rune_theme_codenomad::feedback::retry_row(
                t(if failed {
                    "settings.speech.status.error"
                } else {
                    "settings.speech.save.error"
                }),
                chrome::secondary_action(
                    t("settings.voice.retry"),
                    !active || !prefs.can_retry(),
                    move |s: &mut S| access(s).request_retry(&mut retry.borrow_mut()),
                )
                .key("sound-retry"),
            ));
        }
        let Some(caps) = self.loaded_capabilities() else {
            return if failed {
                body
            } else {
                body.child(rune_theme_codenomad::loading::card(t(
                    "settings.speech.status.loading",
                )))
            };
        };
        if caps.sound_providers.is_empty() {
            return body.child(text(t("settings.voice.unavailable")).role("status"));
        }
        let (listed, offered): (Vec<_>, Vec<_>) =
            caps.sound_providers.iter().partition(|p| connected(p));
        body = body.child(self.connect_bar(&offered, disabled, layers, access));
        if listed.is_empty() {
            body = body.child(rune_theme_codenomad::feedback::empty_box(t(
                "settings.providers.empty.noConfiguredProviders",
            )));
        }
        let count = listed.len();
        for (index, provider) in listed.into_iter().enumerate() {
            let last = index + 1 == count;
            body = body.child(self.provider_card(shared, provider, disabled, last, access));
        }
        body
    }

    /// The services still without a key, then a compatible one.
    fn connect_bar<S: 'static>(
        &self,
        offered: &[&SoundProvider],
        disabled: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let mut choices: Vec<(String, String)> = offered
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        choices.push((String::new(), t("settings.sound.compatible").to_owned()));
        let chosen = self.sound.selected.as_ref();
        let index = chosen
            .and_then(|chosen| choices.iter().position(|(id, _)| id == chosen))
            .unwrap_or(0);
        let labels: Vec<&str> = choices.iter().map(|(_, name)| name.as_str()).collect();
        let pairs = choices.clone();
        // Past the offered services lies the compatible one.
        let target = offered.get(index).map(|p| (*p).clone());
        let open = self.open_picker == Some(Picker::SoundConnect) && !disabled;
        providers::connect_row(
            "sound",
            &labels,
            labels.get(index).copied(),
            disabled,
            open,
            layers,
            move |s: &mut S| {
                access(s).open_picker = (!open).then_some(Picker::SoundConnect);
            },
            move |s: &mut S| access(s).open_picker = None,
            move |s: &mut S, name| {
                let sp = access(s);
                sp.open_picker = None;
                if let Some((id, _)) = pairs.iter().find(|(_, label)| label == name) {
                    sp.sound.selected = Some(id.clone());
                }
            },
            move |s: &mut S, _| {
                let form = target.as_ref().map_or_else(Form::add, Form::connect);
                access(s).open_sound_form(form);
            },
        )
    }

    fn open_sound_form(&mut self, form: Form) {
        self.sound.leave();
        // An earlier failure is not this dialog's.
        self.saved_from = None;
        self.sound.form = Some(form);
    }

    fn form_field(&mut self, field: Field) -> &mut TextEdit {
        let form = self.sound.form.as_mut();
        &mut form.expect("the edited form is open").fields[field as usize]
    }

    fn submit_sound_form(&mut self, prefs: &mut Preferences) {
        if let Some(patch) = self.sound.form.as_ref().and_then(Form::patch)
            && self.save(prefs, Card::Sound, patch)
        {
            self.sound.submitted = true;
        }
    }

    /// A connected provider: its name, its actions and what it does.
    fn provider_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        provider: &SoundProvider,
        disabled: bool,
        last: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let id = provider.id.clone();
        let edited = provider.clone();
        let edit = chrome::tool_icon_button(
            "pencil",
            &format!("{} {}", t("hotkeys.edit"), provider.name),
            disabled,
            move |s: &mut S, _| access(s).open_sound_form(Form::edit(&edited)),
        )
        .key(format!("sound-edit-{id}"));
        // An environment key is the host's: nothing to remove.
        let remove = if provider.key == SoundKey::Environment {
            chrome::account_env_badge(t("settings.providers.source.env"))
                .key(format!("sound-env-{id}"))
        } else {
            let removal = if fixed(&id) {
                Removal::Key
            } else {
                Removal::Provider
            };
            let target = id.clone();
            chrome::tool_icon_button(
                "trash",
                &format!("{} {}", t("folderSelection.servers.remove"), provider.name),
                disabled,
                move |s: &mut S, _| access(s).sound.confirm = Some((target.clone(), removal)),
            )
            .key(format!("sound-remove-{id}"))
        };
        let abilities: Vec<&str> = [
            ("settings.voice.dictation.title", &provider.stt_model),
            ("settings.voice.playback.title", &provider.tts_model),
            ("settings.voice.conversation.title", &provider.live_model),
        ]
        .into_iter()
        .filter_map(|(title, model)| model.as_ref().map(|_| t(title)))
        .collect();
        let summary = if abilities.is_empty() {
            t("settings.voice.conversation.modelMissing").to_owned()
        } else {
            abilities.join(" · ")
        };
        let mut card = col()
            .full_width()
            .separate(Space::Xs)
            .child(chrome::provider_card_header(
                &provider.name,
                None,
                [edit, remove],
            ))
            // Only a compatible service is listed without a key.
            .children((provider.key == SoundKey::Missing).then(|| {
                layout::action_row().child(chip::status_badge(t(
                    "settings.voice.conversation.keyMissing",
                )))
            }))
            .child(text(summary).text_role(TextRole::Small).wrap());
        let confirm = self.sound.confirm.as_ref();
        if let Some(&(_, removal)) = confirm.filter(|(on, _)| *on == id) {
            card = card.child(self.removal(shared, provider, removal, disabled, access));
        }
        chrome::listed_card(card, last).key(format!("sound-provider-{id}"))
    }

    /// Whether the Voice page has this provider chosen for something.
    fn voice_uses(&self, id: &str) -> bool {
        let live = self.conversation.engine.provider();
        live.is_some_and(|engine| engine.sound_provider() == id)
            || self.loaded_capabilities().is_some_and(|caps| {
                [&caps.stt_provider, &caps.tts_provider]
                    .iter()
                    .any(|chosen| chosen.as_deref() == Some(id))
            })
    }

    fn removal<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        provider: &SoundProvider,
        removal: Removal,
        disabled: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let owner = shared.clone();
        let target = provider.id.clone();
        let title =
            t("folderSelection.remoteProject.removeConfirm").replace("{name}", &provider.name);
        let mut confirm = InlineConfirm::new("sound-confirm", title)
            .heading(InlineConfirmHeading::Alert)
            .focus_return(format!("sound-edit-{target}"))
            .cancel(t("alertDialog.actions.cancel"), move |s: &mut S| {
                access(s).sound.confirm = None
            })
            .confirm_disabled(disabled)
            .confirm_key(format!("sound-confirm-{}", provider.id))
            .confirm_danger_tx(t("folderSelection.servers.remove"), move |s: &mut S, tx| {
                let sp = access(s);
                sp.sound.confirm = None;
                sp.save(&mut owner.borrow_mut(), Card::Sound, removal.patch(&target));
                // The card goes away with its Edit button; the picker is back once this is saved.
                tx.focus_when_shown("sound-connect-select-trigger", tx.focus_visible());
            });
        if self.voice_uses(&provider.id) {
            confirm = confirm.message(t("settings.sound.inUse"));
        }
        confirm.build()
    }

    fn provider_dialog<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        form: &Form,
        active: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let saving = prefs.speech.saving();
        let disabled = !active || !prefs.speech_server_ready();
        let mut body = col().full_width().separate(Space::Sm);
        if self.save_failed(&prefs, Card::Sound) {
            body = body.child(rune_theme_codenomad::feedback::inline_error(t(
                if form.refused_url() {
                    "sessionPreview.open.invalidUrl"
                } else {
                    "settings.speech.save.error"
                },
            )));
        }
        for field in Field::ALL.into_iter().filter(|field| form.asks(*field)) {
            let edit = &form.fields[field as usize];
            let (key, label) = match field {
                Field::Name => ("sound-name", "sidecars.form.name"),
                Field::BaseUrl => ("sound-base-url", "settings.speech.baseUrl.title"),
                Field::Key => {
                    let hint = if form.keeps_key() {
                        "settings.voice.conversation.keySaved"
                    } else {
                        "settings.providers.apiKey.placeholder"
                    };
                    let owner = shared.clone();
                    // Enter submits where the key is the only field, as under Models.
                    let alone = form.connecting && !form.compatible();
                    body = body.child(providers::api_key_field(
                        edit,
                        "sound-api-key",
                        t(hint),
                        disabled,
                        move |s: &mut S| access(s).form_field(field),
                        move |s: &mut S, _| {
                            if alone {
                                access(s).submit_sound_form(&mut owner.borrow_mut());
                            }
                        },
                    ));
                    continue;
                }
                Field::SttModel => ("sound-stt-model", "settings.speech.sttModel.title"),
                Field::TtsModel => ("sound-tts-model", "settings.speech.ttsModel.title"),
                Field::LiveModel => ("sound-live-model", "settings.sound.liveModel"),
            };
            let hint = match field {
                Field::BaseUrl => Some(t("settings.speech.baseUrl.placeholder")),
                _ => form.default_model(field),
            };
            let input = hint.map_or_else(
                || layout::literal_field(edit),
                |hint| layout::hinted_field(edit, hint),
            );
            let input = input
                .label(t(label))
                .disabled(disabled)
                .on_edit(move |s: &mut S| access(s).form_field(field));
            let input = form_controls::build_text_input(input).key(key);
            body = body.child(form_controls::labeled_field(t(label), input));
        }
        let owner = shared.clone();
        let action = if form.connecting {
            "settings.providers.actions.continue"
        } else {
            "settings.speech.save.action"
        };
        body = body.child(rune_theme_codenomad::button::modal_footer([
            chrome::primary_action(
                t(action),
                disabled || saving || form.patch().is_none(),
                move |s: &mut S| access(s).submit_sound_form(&mut owner.borrow_mut()),
            )
            .busy(saving)
            .key("sound-save"),
        ]));
        let provider = self
            .loaded_capabilities()
            .and_then(|caps| caps.sound_provider(&form.id));
        let name = provider.map_or(form.id.as_str(), |p| p.name.as_str());
        let (title, origin) = if form.connecting {
            let title = if fixed(&form.id) {
                t("settings.providers.auth.title").replace("{provider}", name)
            } else {
                t("settings.sound.compatible").to_owned()
            };
            (title, "sound-connect-button".to_owned())
        } else {
            let title = format!("{} {name}", t("hotkeys.edit"));
            (title, format!("sound-edit-{}", form.id))
        };
        let close = close_button(
            CloseKind::Window,
            t("settings.providers.actions.close"),
            move |s: &mut S, _| access(s).sound.leave(),
        )
        .key("sound-close");
        chrome::modal_dialog(
            "sound-provider-dialog",
            &title,
            close,
            body,
            Some(&origin),
            move |s: &mut S, _| access(s).sound.leave(),
        )
    }
}
