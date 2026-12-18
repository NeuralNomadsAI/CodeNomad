//! API credentials disclosure body rendering for Preferences → Voice.
use super::super::{Direction, InfoTip, Speech, TextField};
use crate::strings::t;
use codenomad_client::settings::speech::{SpeechSettings, js_trim};
use rune::{El, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, info_trigger,
    layout::{self, Layout},
    section_header::{self, HeaderScale},
    settings as chrome,
};

impl Speech {
    pub(super) fn view_credentials_body<S: 'static>(
        &self,
        saved: &SpeechSettings,
        separate_supported: bool,
        separate: bool,
        disabled: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let mut body = col().full_width().separate(Space::Xs);
        if separate_supported {
            let label = t("settings.speech.separateProviders.title");
            body = body.child(chrome::setting_row(
                label,
                rune_theme_codenomad::selection_controls::Switch::new(label, separate)
                    .disabled(disabled)
                    .on_toggle(move |s: &mut S| {
                        access(s).drafts.separate_providers = Some(!separate);
                    })
                    .build()
                    .key("speech-separate-providers"),
            ));
        }

        body = self.append_direction_fields(
            body,
            DirectionSpec {
                key_prefix: "speech-shared",
                section_title: None,
                api_key_label: t("settings.speech.apiKey.title"),
                stored_note: t("settings.speech.apiKey.storedNote"),
                clear_action: t("settings.speech.apiKey.clearAction"),
                clear_pending: t("settings.speech.apiKey.clearPending"),
                base_url_label: t("settings.speech.baseUrl.title"),
                base_url_info: t("settings.speech.baseUrl.subtitle"),
                base_url_placeholder: t("settings.speech.baseUrl.placeholder"),
                model_label: t("settings.speech.sttModel.title"),
                key_tip: InfoTip::SharedApiKey,
                url_tip: InfoTip::SharedBaseUrl,
                has_api_key: saved.has_api_key,
                clear_key: self.drafts.shared_key.clear_key,
                api_key_edit: &self.drafts.shared_key.edit,
                base_url_edit: &self.drafts.shared_base_url.edit,
                model_edit: &self.drafts.stt_model.edit,
            },
            disabled,
            move |s| &mut access(s).drafts.shared_key.edit,
            move |s| access(s).drafts.on_key_change(Direction::Shared),
            move |s| access(s).drafts.shared_key.clear_key = true,
            move |s| &mut access(s).drafts.shared_base_url.edit,
            move |s| access(s).drafts.on_text_change(TextField::SharedBaseUrl),
            move |s| &mut access(s).drafts.stt_model.edit,
            move |s| access(s).drafts.on_text_change(TextField::SttModel),
            access,
        );

        let shared_tts_model = chrome::tracked_text_field(
            &self.drafts.tts_model.edit,
            "speech-shared-tts-model",
            t("settings.speech.ttsModel.title"),
            None,
            false,
            disabled,
            move |s| &mut access(s).drafts.tts_model.edit,
            move |s| access(s).drafts.on_text_change(TextField::TtsModel),
        );
        body = body.child(chrome::field_row(
            t("settings.speech.ttsModel.title"),
            None,
            shared_tts_model,
        ));

        if separate {
            body = self.append_direction_fields(
                body,
                DirectionSpec {
                    key_prefix: "speech-stt",
                    section_title: Some(t("settings.speech.stt.section.title")),
                    api_key_label: t("settings.speech.stt.apiKey.title"),
                    stored_note: t("settings.speech.stt.apiKey.storedNote"),
                    clear_action: t("settings.speech.stt.apiKey.clearAction"),
                    clear_pending: t("settings.speech.stt.apiKey.clearPending"),
                    base_url_label: t("settings.speech.stt.baseUrl.title"),
                    base_url_info: t("settings.speech.stt.baseUrl.subtitle"),
                    base_url_placeholder: t("settings.speech.stt.baseUrl.placeholder"),
                    model_label: t("settings.speech.stt.model.title"),
                    key_tip: InfoTip::SttApiKey,
                    url_tip: InfoTip::SttBaseUrl,
                    has_api_key: saved.stt.has_api_key,
                    clear_key: self.drafts.stt_key.clear_key,
                    api_key_edit: &self.drafts.stt_key.edit,
                    base_url_edit: &self.drafts.stt_base_url.edit,
                    model_edit: &self.drafts.stt_model_dir.edit,
                },
                disabled,
                move |s| &mut access(s).drafts.stt_key.edit,
                move |s| access(s).drafts.on_key_change(Direction::Stt),
                move |s| access(s).drafts.stt_key.clear_key = true,
                move |s| &mut access(s).drafts.stt_base_url.edit,
                move |s| access(s).drafts.on_text_change(TextField::SttBaseUrl),
                move |s| &mut access(s).drafts.stt_model_dir.edit,
                move |s| access(s).drafts.on_text_change(TextField::SttModelDir),
                access,
            );

            body = self.append_direction_fields(
                body,
                DirectionSpec {
                    key_prefix: "speech-tts",
                    section_title: Some(t("settings.speech.tts.section.title")),
                    api_key_label: t("settings.speech.tts.apiKey.title"),
                    stored_note: t("settings.speech.tts.apiKey.storedNote"),
                    clear_action: t("settings.speech.tts.apiKey.clearAction"),
                    clear_pending: t("settings.speech.tts.apiKey.clearPending"),
                    base_url_label: t("settings.speech.tts.baseUrl.title"),
                    base_url_info: t("settings.speech.tts.baseUrl.subtitle"),
                    base_url_placeholder: t("settings.speech.tts.baseUrl.placeholder"),
                    model_label: t("settings.speech.tts.model.title"),
                    key_tip: InfoTip::TtsApiKey,
                    url_tip: InfoTip::TtsBaseUrl,
                    has_api_key: saved.tts.has_api_key,
                    clear_key: self.drafts.tts_key.clear_key,
                    api_key_edit: &self.drafts.tts_key.edit,
                    base_url_edit: &self.drafts.tts_base_url.edit,
                    model_edit: &self.drafts.tts_model_dir.edit,
                },
                disabled,
                move |s| &mut access(s).drafts.tts_key.edit,
                move |s| access(s).drafts.on_key_change(Direction::Tts),
                move |s| access(s).drafts.tts_key.clear_key = true,
                move |s| &mut access(s).drafts.tts_base_url.edit,
                move |s| access(s).drafts.on_text_change(TextField::TtsBaseUrl),
                move |s| &mut access(s).drafts.tts_model_dir.edit,
                move |s| access(s).drafts.on_text_change(TextField::TtsModelDir),
                access,
            );
        }

        body
    }

    #[allow(clippy::too_many_arguments)]
    fn append_direction_fields<S: 'static>(
        &self,
        mut body: El,
        spec: DirectionSpec<'_>,
        disabled: bool,
        edit_key: impl Fn(&mut S) -> &mut TextEdit + 'static,
        change_key: impl Fn(&mut S) + 'static,
        clear_key_action: impl Fn(&mut S) + 'static,
        edit_url: impl Fn(&mut S) -> &mut TextEdit + 'static,
        change_url: impl Fn(&mut S) + 'static,
        edit_model: impl Fn(&mut S) -> &mut TextEdit + 'static,
        change_model: impl Fn(&mut S) + 'static,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        if let Some(title) = spec.section_title {
            body = body.child(section_header::heading(title, HeaderScale::Title));
        }
        let key_typed = !js_trim(&spec.api_key_edit.text).is_empty();
        let show_saved = spec.has_api_key && !spec.clear_key;
        let key_info = show_saved.then(|| {
            let tip = spec.key_tip;
            info_trigger::tip(
                spec.api_key_label,
                spec.stored_note,
                self.info_open == Some(tip),
                move |s: &mut S| {
                    let sp = access(s);
                    sp.info_open = (sp.info_open != Some(tip)).then_some(tip);
                },
            )
            .key(format!("{}-key-info", spec.key_prefix))
        });
        let key_placeholder = show_saved.then(|| t("settings.voice.conversation.keySaved"));
        let key_field = chrome::tracked_text_field(
            spec.api_key_edit,
            &format!("{}-api-key", spec.key_prefix),
            spec.api_key_label,
            key_placeholder,
            true,
            disabled,
            edit_key,
            change_key,
        );
        body = body.child(chrome::field_row(spec.api_key_label, key_info, key_field));

        if spec.has_api_key && !key_typed {
            if spec.clear_key {
                body = body.child(text(spec.clear_pending).wrap().role("status"));
            } else {
                body = body.child(
                    layout::action_row().child(
                        layout::button(spec.clear_action, disabled, clear_key_action)
                            .key(format!("{}-clear-key", spec.key_prefix)),
                    ),
                );
            }
        }

        let url_tip = spec.url_tip;
        let url_info = info_trigger::tip(
            spec.base_url_label,
            spec.base_url_info,
            self.info_open == Some(url_tip),
            move |s: &mut S| {
                let sp = access(s);
                sp.info_open = (sp.info_open != Some(url_tip)).then_some(url_tip);
            },
        )
        .key(format!("{}-url-info", spec.key_prefix));
        let url_field = chrome::tracked_text_field(
            spec.base_url_edit,
            &format!("{}-base-url", spec.key_prefix),
            spec.base_url_label,
            Some(spec.base_url_placeholder),
            false,
            disabled,
            edit_url,
            change_url,
        );
        body = body.child(chrome::field_row(
            spec.base_url_label,
            Some(url_info),
            url_field,
        ));

        let model_field = chrome::tracked_text_field(
            spec.model_edit,
            &format!("{}-model", spec.key_prefix),
            spec.model_label,
            None,
            false,
            disabled,
            edit_model,
            change_model,
        );
        body.child(chrome::field_row(spec.model_label, None, model_field))
    }
}

struct DirectionSpec<'a> {
    key_prefix: &'static str,
    section_title: Option<&'static str>,
    api_key_label: &'static str,
    stored_note: &'static str,
    clear_action: &'static str,
    clear_pending: &'static str,
    base_url_label: &'static str,
    base_url_info: &'static str,
    base_url_placeholder: &'static str,
    model_label: &'static str,
    key_tip: InfoTip,
    url_tip: InfoTip,
    has_api_key: bool,
    clear_key: bool,
    api_key_edit: &'a TextEdit,
    base_url_edit: &'a TextEdit,
    model_edit: &'a TextEdit,
}
