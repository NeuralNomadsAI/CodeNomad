//! Playback mode and output format, folded away.
use super::super::{Card, InfoTip, Picker, Speech};
use crate::{settings::preferences::Preferences, strings::t};
use codenomad_client::settings::{
    Owner,
    speech::{SpeechPlaybackMode, SpeechTtsFormat, normalize_speech_settings},
};
use rune::{El, col};
use rune_theme_codenomad::{Space, info_trigger, layout::Layout, settings as chrome};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

impl Speech {
    pub(super) fn view_advanced_card<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        prefs: &Preferences,
        active: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let mut body = col().full_width().separate(Space::Sm);
        if self.advanced_open {
            let saved = normalize_speech_settings(prefs.saved(Owner::Server));
            let disabled = !active || !prefs.speech_server_ready();

            let mode_labels = SpeechPlaybackMode::ALL.map(|m| t(m.label_key()));
            let mode_index = SpeechPlaybackMode::ALL
                .iter()
                .position(|&m| m == saved.playback_mode)
                .unwrap_or(0);
            let mode_open = self.open_picker == Some(Picker::PlaybackMode) && !disabled;
            let owner = shared.clone();
            let mode_picker = chrome::build_stacked_picker(
                chrome::wide_picker(
                    "speech-playback-mode",
                    t("settings.speech.playbackMode.title"),
                    &mode_labels,
                )
                .current(Some(mode_labels[mode_index]))
                .disabled(disabled)
                .open(mode_open)
                .on_toggle(move |s: &mut S| {
                    access(s).open_picker = (!mode_open).then_some(Picker::PlaybackMode);
                })
                .on_close(move |s: &mut S| access(s).open_picker = None)
                .on_choose(move |s: &mut S, label, _| {
                    let sp = access(s);
                    sp.open_picker = None;
                    let chosen = mode_labels.iter().position(|&l| l == label);
                    if let Some(index) = chosen.filter(|&index| index != mode_index) {
                        let mode = SpeechPlaybackMode::ALL[index].as_str();
                        let patch = json!({"speech": {"playbackMode": mode}});
                        sp.save(&mut owner.borrow_mut(), Card::Advanced, patch);
                    }
                }),
                layers,
            );
            let mode_info = info_trigger::tip(
                t("settings.speech.playbackMode.title"),
                t("settings.speech.playbackMode.subtitle"),
                self.info_open == Some(InfoTip::PlaybackMode),
                move |s: &mut S| {
                    let sp = access(s);
                    sp.info_open = (sp.info_open != Some(InfoTip::PlaybackMode))
                        .then_some(InfoTip::PlaybackMode);
                },
            )
            .key("speech-info-playbackMode");

            let format_labels: Vec<&str> = SpeechTtsFormat::ALL.iter().map(|f| f.label()).collect();
            let format_index = SpeechTtsFormat::ALL
                .iter()
                .position(|&f| f == saved.tts_format)
                .unwrap_or(0);
            let format_open = self.open_picker == Some(Picker::TtsFormat) && !disabled;
            let owner = shared.clone();
            let format_picker = chrome::build_stacked_picker(
                chrome::wide_picker(
                    "speech-tts-format",
                    t("settings.speech.ttsFormat.title"),
                    &format_labels,
                )
                .current(Some(format_labels[format_index]))
                .disabled(disabled)
                .open(format_open)
                .on_toggle(move |s: &mut S| {
                    access(s).open_picker = (!format_open).then_some(Picker::TtsFormat);
                })
                .on_close(move |s: &mut S| access(s).open_picker = None)
                .on_choose(move |s: &mut S, label, _| {
                    let sp = access(s);
                    sp.open_picker = None;
                    let chosen = SpeechTtsFormat::ALL.iter().position(|f| f.label() == label);
                    if let Some(index) = chosen.filter(|&index| index != format_index) {
                        let format = SpeechTtsFormat::ALL[index].as_str();
                        let patch = json!({"speech": {"ttsFormat": format}});
                        sp.save(&mut owner.borrow_mut(), Card::Advanced, patch);
                    }
                }),
                layers,
            );

            body = body.child(chrome::divided_rows([
                chrome::picker_row(
                    t("settings.speech.playbackMode.title"),
                    Some(mode_info),
                    mode_picker,
                ),
                chrome::picker_row(t("settings.speech.ttsFormat.title"), None, format_picker),
            ]));
            if self.save_failed(prefs, Card::Advanced) {
                body = body.child(rune_theme_codenomad::feedback::inline_error(t(
                    "settings.speech.save.error",
                )));
            }
        }
        chrome::card(chrome::disclosure(
            t("settings.nav.advanced"),
            self.advanced_open,
            body,
            move |s: &mut S| {
                let sp = access(s);
                sp.advanced_open = !sp.advanced_open;
            },
        ))
        .key("speech-advanced")
    }
}
