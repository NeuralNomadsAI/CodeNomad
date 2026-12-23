//! The Sound group under Models, Web search and Images.
use super::super::{Card, Speech};
use super::{Field, Form, Removal};
use crate::{settings::preferences::Preferences, strings::t};
use codenomad_client::settings::speech::{
    GEMINI_PROVIDER, OPENAI_PROVIDER, SoundKey, SoundProvider,
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, form_controls,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

impl Speech {
    pub(in crate::settings) fn sound_view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        active: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let mut body = col().full_width().separate(Space::Sm);
        if self.sound.open {
            body = self.sound_body(body, shared, active, access);
        }
        chrome::card(chrome::disclosure(
            t("settings.sound.title"),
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
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let failed = self.cap_failed() || prefs.speech_server_failed();
        let disabled = !active || !prefs.speech_server_ready();
        if failed || self.save_failed(&prefs, Card::Sound) {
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
        for provider in &caps.sound_providers {
            body = body.child(self.provider_row(shared, provider, disabled, access));
            if let Some(form) = self.sound.form.as_ref().filter(|f| f.id == provider.id) {
                body = body.child(self.provider_form(shared, form, disabled, access));
            }
        }
        match &self.sound.form {
            Some(form) if caps.sound_provider(&form.id).is_none() => {
                body.child(self.provider_form(shared, form, disabled, access))
            }
            _ => body.child(
                chrome::trailing_action_row().child(
                    chrome::secondary_action(
                        t("settings.sound.addCompatible"),
                        disabled,
                        move |s: &mut S| access(s).sound.form = Some(Form::add()),
                    )
                    .key("sound-add"),
                ),
            ),
        }
    }

    fn provider_row<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        provider: &SoundProvider,
        disabled: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let id = provider.id.clone();
        let state = t(match provider.key {
            SoundKey::Saved => "settings.voice.conversation.keySaved",
            SoundKey::Environment => "settings.providers.source.env",
            SoundKey::Missing => "settings.voice.conversation.keyMissing",
        });
        let mut actions = Vec::new();
        let confirming = self.sound.confirm.as_ref().filter(|(on, _)| *on == id);
        if let Some(&(_, removal)) = confirming {
            let owner = shared.clone();
            let target = id.clone();
            let label = t(match removal {
                Removal::Key => "settings.speech.apiKey.clearAction",
                Removal::Provider => "folderSelection.servers.remove",
            });
            actions.push(
                chrome::primary_action(label, disabled, move |s: &mut S| {
                    let sp = access(s);
                    sp.sound.confirm = None;
                    sp.save(&mut owner.borrow_mut(), Card::Sound, removal.patch(&target));
                })
                .key(format!("sound-confirm-{id}")),
            );
            actions.push(chrome::secondary_action(
                t("alertDialog.actions.cancel"),
                false,
                move |s: &mut S| access(s).sound.confirm = None,
            ));
        } else {
            let edited = provider.clone();
            actions.push(
                chrome::tool_icon_button(
                    "pencil",
                    &format!("{} {}", t("hotkeys.edit"), provider.name),
                    disabled,
                    move |s: &mut S, _| access(s).sound.form = Some(Form::edit(&edited)),
                )
                .key(format!("sound-edit-{id}")),
            );
            if provider.key == SoundKey::Saved {
                let target = id.clone();
                actions.push(
                    chrome::text_link_button(
                        t("settings.speech.apiKey.clearAction"),
                        disabled,
                        move |s: &mut S, _| {
                            access(s).sound.confirm = Some((target.clone(), Removal::Key));
                        },
                    )
                    .key(format!("sound-clear-{id}")),
                );
            }
            let compatible = id != OPENAI_PROVIDER && id != GEMINI_PROVIDER;
            if compatible && (provider.stored || provider.key == SoundKey::Saved) {
                let target = id.clone();
                actions.push(
                    chrome::tool_icon_button(
                        "trash",
                        &format!("{} {}", t("folderSelection.servers.remove"), provider.name),
                        disabled,
                        move |s: &mut S, _| {
                            access(s).sound.confirm = Some((target.clone(), Removal::Provider));
                        },
                    )
                    .key(format!("sound-remove-{id}")),
                );
            }
        }
        chrome::sound_provider_row(
            format!("sound-provider-{id}"),
            &provider.name,
            state,
            actions,
        )
    }

    fn provider_form<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        form: &Form,
        disabled: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let mut fields = col().full_width().separate(Space::Xs);
        for field in Field::ALL.into_iter().filter(|field| form.shows(*field)) {
            let (key, label) = match field {
                Field::Name => ("sound-name", "sidecars.form.name"),
                Field::BaseUrl => ("sound-base-url", "settings.speech.baseUrl.title"),
                Field::Key => ("sound-api-key", "settings.speech.apiKey.title"),
                Field::SttModel => ("sound-stt-model", "settings.speech.sttModel.title"),
                Field::TtsModel => ("sound-tts-model", "settings.speech.ttsModel.title"),
                Field::LiveModel => ("sound-live-model", "settings.sound.liveModel"),
            };
            let edit = &form.fields[field as usize];
            let input = match field {
                Field::Key if form.keeps_key() => {
                    layout::hinted_field(edit, t("settings.speech.apiKey.storedNote"))
                }
                Field::BaseUrl => {
                    layout::hinted_field(edit, t("settings.speech.baseUrl.placeholder"))
                }
                _ => layout::literal_field(edit),
            };
            let input = input
                .label(t(label))
                .disabled(disabled)
                .on_edit(move |s: &mut S| {
                    let form = access(s)
                        .sound
                        .form
                        .as_mut()
                        .expect("the edited form is open");
                    &mut form.fields[field as usize]
                });
            let input = if field == Field::Key {
                input.secure().revealed(false).autofill(rune::Autofill::Off)
            } else {
                input
            };
            let input = form_controls::build_text_input(input).key(key);
            fields = fields.child(chrome::field_row(t(label), None, input));
        }
        let owner = shared.clone();
        fields
            .child(
                chrome::trailing_action_row()
                    .child(
                        chrome::secondary_action(
                            t("alertDialog.actions.cancel"),
                            false,
                            move |s: &mut S| access(s).sound.leave(),
                        )
                        .key("sound-cancel"),
                    )
                    .child(
                        chrome::primary_action(
                            t("settings.speech.save.action"),
                            disabled || form.patch().is_none(),
                            move |s: &mut S| {
                                let sp = access(s);
                                let patch = sp.sound.form.as_ref().and_then(Form::patch);
                                if let Some(patch) = patch {
                                    sp.sound.submitted =
                                        sp.save(&mut owner.borrow_mut(), Card::Sound, patch);
                                }
                            },
                        )
                        .key("sound-save"),
                    ),
            )
            .key("sound-form")
    }
}
