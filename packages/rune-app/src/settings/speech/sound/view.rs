//! The Voice group under Models, Web search and Images, and its add or edit dialog.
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
            body = self.sound_body(body, shared, active, access);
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
        for provider in &caps.sound_providers {
            body = body.child(self.provider_row(provider, disabled, access));
            let confirm = self.sound.confirm.as_ref();
            if let Some(&(_, removal)) = confirm.filter(|(on, _)| *on == provider.id) {
                body = body.child(self.removal(shared, provider, removal, disabled, access));
            }
        }
        body.child(
            chrome::trailing_action_row().child(
                chrome::secondary_action(
                    t("settings.sound.addCompatible"),
                    disabled,
                    move |s: &mut S| access(s).open_sound_form(Form::add()),
                )
                .key("sound-add"),
            ),
        )
    }

    fn open_sound_form(&mut self, form: Form) {
        self.sound.leave();
        // An earlier failure is not this dialog's.
        self.saved_from = None;
        self.sound.form = Some(form);
    }

    fn provider_row<S: 'static>(
        &self,
        provider: &SoundProvider,
        disabled: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let id = provider.id.clone();
        // The key's state, then what the provider can do, in the Voice page's words.
        let key = match provider.key {
            SoundKey::Saved => "settings.voice.conversation.keySaved",
            SoundKey::Environment => "settings.providers.source.env",
            SoundKey::Missing => "settings.voice.conversation.keyMissing",
        };
        let abilities = [
            (&provider.stt_model, "settings.voice.dictation.title"),
            (&provider.tts_model, "settings.voice.playback.title"),
            (&provider.live_model, "settings.voice.conversation.title"),
        ];
        let state: Vec<&str> = std::iter::once(t(key))
            .chain(abilities.iter().filter(|a| a.0.is_some()).map(|a| t(a.1)))
            .collect();
        let edited = provider.clone();
        let mut actions = vec![
            chrome::tool_icon_button(
                "pencil",
                &format!("{} {}", t("hotkeys.edit"), provider.name),
                disabled,
                move |s: &mut S, _| access(s).open_sound_form(Form::edit(&edited)),
            )
            .key(format!("sound-edit-{id}")),
        ];
        // An environment key is the host's: nothing to clear.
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
        if id != OPENAI_PROVIDER && id != GEMINI_PROVIDER {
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
        chrome::sound_provider_row(
            format!("sound-provider-{id}"),
            &provider.name,
            &state.join(" · "),
            actions,
        )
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
        let (title, action) = match removal {
            Removal::Key => (
                "settings.sound.clearKeyConfirm",
                "settings.speech.apiKey.clearAction",
            ),
            Removal::Provider => (
                "folderSelection.remoteProject.removeConfirm",
                "folderSelection.servers.remove",
            ),
        };
        let owner = shared.clone();
        let target = provider.id.clone();
        let title = t(title).replace("{name}", &provider.name);
        let mut confirm = InlineConfirm::new("sound-confirm", title)
            .heading(InlineConfirmHeading::Alert)
            .focus_return(format!("sound-edit-{target}"))
            .cancel(t("alertDialog.actions.cancel"), move |s: &mut S| {
                access(s).sound.confirm = None
            })
            .confirm_disabled(disabled)
            .confirm_key(format!("sound-confirm-{}", provider.id))
            .confirm_danger(t(action), move |s: &mut S| {
                let sp = access(s);
                sp.sound.confirm = None;
                sp.save(&mut owner.borrow_mut(), Card::Sound, removal.patch(&target));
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
        for field in Field::ALL.into_iter().filter(|field| form.shows(*field)) {
            let (key, label) = match field {
                Field::Name => ("sound-name", "sidecars.form.name"),
                Field::BaseUrl => ("sound-base-url", "settings.speech.baseUrl.title"),
                Field::Key => ("sound-api-key", "settings.speech.apiKey.title"),
                Field::SttModel => ("sound-stt-model", "settings.speech.sttModel.title"),
                Field::TtsModel => ("sound-tts-model", "settings.speech.ttsModel.title"),
                Field::LiveModel => ("sound-live-model", "settings.sound.liveModel"),
            };
            let hint = match field {
                Field::Key if form.keeps_key() => Some(t("settings.voice.conversation.keySaved")),
                Field::BaseUrl => Some(t("settings.speech.baseUrl.placeholder")),
                _ => form.default_model(field),
            };
            let edit = &form.fields[field as usize];
            let input = hint.map_or_else(
                || layout::literal_field(edit),
                |hint| layout::hinted_field(edit, hint),
            );
            let input = input
                .label(t(label))
                .disabled(disabled)
                .on_edit(move |s: &mut S| {
                    let form = access(s).sound.form.as_mut();
                    &mut form.expect("the edited form is open").fields[field as usize]
                });
            let input = if field == Field::Key {
                input.secure().revealed(false).autofill(rune::Autofill::Off)
            } else {
                input
            };
            let input = form_controls::build_text_input(input).key(key);
            body = body.child(form_controls::labeled_field(t(label), input));
        }
        let owner = shared.clone();
        body = body.child(rune_theme_codenomad::button::modal_footer([
            chrome::primary_action(
                t("settings.speech.save.action"),
                disabled || saving || form.patch().is_none(),
                move |s: &mut S| {
                    let sp = access(s);
                    let patch = sp.sound.form.as_ref().and_then(Form::patch);
                    if let Some(patch) = patch
                        && sp.save(&mut owner.borrow_mut(), Card::Sound, patch)
                    {
                        sp.sound.submitted = true;
                    }
                },
            )
            .busy(saving)
            .key("sound-save"),
        ]));
        let provider = self
            .loaded_capabilities()
            .and_then(|caps| caps.sound_provider(&form.id));
        let (title, origin) = if form.added {
            let title = t("settings.sound.addCompatible").to_owned();
            (title, "sound-add".to_owned())
        } else {
            let name = provider.map_or(form.id.as_str(), |p| p.name.as_str());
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
