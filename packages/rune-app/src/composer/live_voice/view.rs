use std::rc::Rc;

use codenomad_client::live_voice::LiveVoiceEngine;
use rune::{El, Tx};
use rune_theme_codenomad::{
    catalogue,
    floating_window::WindowDrag,
    live_voice::{self as theme_live, ClassicBarProps, ConsentProps, DockProps, TranscriptItem},
};

use super::{
    LiveActivity, LivePhase, TranscriptRole,
    availability::{
        conversation_unavailable_reason, current_session_title, is_conversation_running,
        live_unavailable_key,
    },
    session::{
        dismiss_inner, interrupt, start_live_inner, stop_live, toggle_conversation_tx, toggle_mute,
    },
};
use crate::{State, screen, strings::t};

pub(crate) fn footer_button(s: &State) -> El {
    let locale = crate::strings::locale();
    let active = is_conversation_running(s);
    let label = t(if active {
        "promptInput.conversationMode.disable.title"
    } else {
        "promptInput.conversationMode.enable.title"
    });
    if let Some((reason_key, opens_settings)) = (!active)
        .then(|| conversation_unavailable_reason(s))
        .flatten()
    {
        let help = catalogue::format(
            locale,
            "voice.command.unavailable",
            &[
                ("action", t("voice.command.conversation")),
                ("reason", t(reason_key)),
            ],
        );
        if opens_settings {
            return theme_live::conversation_button(
                label,
                help,
                false,
                false,
                screen::action_tx(&s.input_scope, |s, _| crate::settings::open_voice(s)),
            );
        }
        return theme_live::conversation_button(label, help, false, true, |_: &mut State, _| {});
    }
    theme_live::conversation_button(
        label,
        label.to_owned(),
        active,
        false,
        screen::action_tx(&s.input_scope, toggle_conversation_tx),
    )
}

pub(crate) fn measure(s: &mut State, bounds: [f32; 4]) -> bool {
    s.composer.live_voice.floating.set_host_bounds(bounds) && s.composer.live_voice.is_open()
}

fn drag(s: &mut State, gesture: WindowDrag, tx: &mut Tx) {
    s.composer.live_voice.floating.drag(gesture, tx);
}

fn occurrence_action(
    scope: &Rc<()>,
    occurrence: Option<Rc<()>>,
    run: impl Fn(&mut State, &mut Tx) + 'static,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    screen::action_tx(scope, move |s, tx| {
        if occurrence
            .as_ref()
            .is_some_and(|occ| s.composer.live_voice.same_occurrence(occ))
        {
            run(s, tx);
        }
    })
}

pub(crate) fn overlay(s: &State, layer: &mut Vec<El>) {
    let compact = crate::shell::breakpoints::is_compact_voice_width(s.shell.width());
    let viewport = s.composer.live_voice.floating.viewport();
    let locale = crate::strings::locale();
    let occ = s.composer.live_voice.occurrence();
    let drag_scope = s.input_scope.clone();
    let drag_occ = occ.clone();
    let on_drag = move |s: &mut State, gesture, tx: &mut Tx| {
        if s.current_scope(&drag_scope)
            && drag_occ
                .as_ref()
                .is_some_and(|o| s.composer.live_voice.same_occurrence(o))
        {
            drag(s, gesture, tx);
        }
    };

    match s.composer.live_voice.phase {
        LivePhase::Consent(engine) => {
            let provider = t(match engine {
                LiveVoiceEngine::GeminiLive => "voice.live.provider.gemini",
                LiveVoiceEngine::OpenAiRealtime => "voice.live.provider.openai",
            });
            let company = match engine {
                LiveVoiceEngine::GeminiLive => "Google",
                LiveVoiceEngine::OpenAiRealtime => "OpenAI",
            };
            let title = catalogue::format(
                locale,
                "voice.live.consent.title",
                &[("provider", provider)],
            );
            let audio_line = catalogue::format(
                locale,
                "voice.live.consent.audio",
                &[("provider", provider), ("company", company)],
            );
            let billing_line = catalogue::format(
                locale,
                "voice.live.consent.billing",
                &[("company", company)],
            );
            let unavailable = live_unavailable_key(s, engine).map(|(k, _)| t(k));
            let target_label = current_session_title(s);
            let confirm_label = t(if unavailable.is_some() {
                "voice.live.settings"
            } else {
                "voice.live.consent.start"
            });
            let is_unavail = unavailable.is_some();
            layer.push(theme_live::consent_dialog(
                ConsentProps {
                    title: &title,
                    target_prefix: t("voice.live.target"),
                    target_label: &target_label,
                    audio_line: &audio_line,
                    text_line: t("voice.live.consent.text"),
                    send_line: t("voice.live.consent.send"),
                    billing_line: &billing_line,
                    unavailable_line: unavailable,
                    cancel_label: t("alertDialog.actions.cancel"),
                    confirm_label,
                    compact,
                    viewport,
                    rtl: catalogue::direction(locale) == "rtl",
                },
                &s.composer.live_voice.floating,
                on_drag,
                occurrence_action(&s.input_scope, occ.clone(), |s, tx| {
                    dismiss_inner(s, Some(tx));
                }),
                occurrence_action(&s.input_scope, occ, move |s, tx| {
                    if is_unavail {
                        dismiss_inner(s, Some(tx));
                        crate::settings::open_voice(s);
                    } else {
                        start_live_inner(s, engine, true, Some(tx));
                    }
                }),
            ));
        }
        LivePhase::Starting(engine) | LivePhase::Live(engine) | LivePhase::Ended(engine, _) => {
            let provider = t(match engine {
                LiveVoiceEngine::GeminiLive => "voice.live.provider.gemini",
                LiveVoiceEngine::OpenAiRealtime => "voice.live.provider.openai",
            });
            let title = catalogue::format(locale, "voice.live.title", &[("provider", provider)]);
            let active = matches!(
                s.composer.live_voice.phase,
                LivePhase::Starting(_) | LivePhase::Live(_)
            );
            let live = matches!(s.composer.live_voice.phase, LivePhase::Live(_));
            let failed = matches!(
                s.composer.live_voice.phase,
                LivePhase::Ended(_, reason) if reason.is_error()
            );
            let rt = s.composer.live_voice.runtime.as_ref();
            let muted = rt.is_some_and(|r| r.muted);
            let can_interrupt =
                rt.is_some_and(|r| r.ready && (r.playing || r.response_spoken || r.response_open));
            let activity_level = rt.map_or(0.0, |r| {
                r.audio.activity_level(r.playing || r.response_spoken)
            });
            let status_key = match s.composer.live_voice.phase {
                LivePhase::Ended(_, reason) => reason.status_key(),
                LivePhase::Starting(_) => "voice.live.status.connecting",
                LivePhase::Live(_) if muted => "voice.live.status.muted",
                LivePhase::Live(_) => match rt.map_or(LiveActivity::Listening, |r| r.activity) {
                    LiveActivity::Listening => "voice.live.status.listening",
                    LiveActivity::Thinking => "voice.live.status.thinking",
                    LiveActivity::Speaking => "voice.live.status.speaking",
                },
                LivePhase::Closed | LivePhase::Consent(_) => "voice.live.status.stopped",
            };
            let interrupt_label = t(if engine == LiveVoiceEngine::GeminiLive {
                "voice.live.stopPlayback"
            } else {
                "voice.live.interrupt"
            });
            let target_label = current_session_title(s);
            let rows: Vec<TranscriptItem<'_>> = s
                .composer
                .live_voice
                .transcript
                .iter()
                .map(|row| TranscriptItem {
                    id: row.id,
                    role_label: t(row.role.label_key()),
                    text: &row.text,
                    muted: matches!(row.role, TranscriptRole::Sent | TranscriptRole::Interrupted),
                })
                .collect();
            layer.push(theme_live::dock(
                DockProps {
                    title: &title,
                    stop_label: t("voice.live.stop"),
                    close_label: t("toastHistory.close"),
                    target_prefix: t("voice.live.target"),
                    target_label: &target_label,
                    status_label: t(status_key),
                    transcript_label: t("voice.live.transcript.label"),
                    mute_label: t("voice.live.mute"),
                    interrupt_label,
                    settings_label: t("voice.live.settings"),
                    active,
                    live,
                    failed,
                    muted,
                    can_interrupt,
                    activity_level,
                    compact,
                    viewport,
                    rtl: catalogue::direction(locale) == "rtl",
                    rows: &rows,
                },
                &s.composer.live_voice.floating,
                on_drag,
                occurrence_action(&s.input_scope, occ.clone(), |s, _| {
                    if matches!(
                        s.composer.live_voice.phase,
                        LivePhase::Starting(_) | LivePhase::Live(_)
                    ) {
                        stop_live(s);
                    }
                }),
                occurrence_action(&s.input_scope, occ.clone(), |s, tx| {
                    dismiss_inner(s, Some(tx));
                }),
                occurrence_action(&s.input_scope, occ.clone(), |s, _| toggle_mute(s)),
                occurrence_action(&s.input_scope, occ.clone(), |s, _| interrupt(s)),
                occurrence_action(&s.input_scope, occ, |s, _| {
                    crate::settings::open_voice(s);
                }),
            ));
        }
        LivePhase::Closed => {}
    }
}

pub(crate) fn view(s: &State) -> Option<El> {
    let compact = crate::shell::breakpoints::is_compact_voice_width(s.shell.width());
    // Classic Conversation Mode compact bar when active.
    if crate::chat::speech::is_conversation_mode(s) {
        let pb = &s.transcript_display.messages.speech;
        let paused = pb.conversation_paused;
        let has_active = pb.has_active_or_queued();
        let status = t(if paused {
            "missions.control.run.paused"
        } else if pb.is_active() {
            "voice.live.status.speaking"
        } else {
            "voice.live.status.listening"
        });
        let pause_or_resume = t(if paused {
            "missionsPanel.action.resume"
        } else {
            "missionsPanel.action.pause"
        });
        return Some(theme_live::classic_bar(
            ClassicBarProps {
                title: t("voice.command.conversation"),
                status,
                pause_or_resume_label: pause_or_resume,
                stop_label: t("messageItem.actions.stopSpeech"),
                disable_label: t("promptInput.conversationMode.disable.title"),
                paused,
                has_active_playback: has_active,
                compact,
            },
            screen::action_tx(&s.input_scope, |s, _| {
                crate::chat::speech::toggle_conversation_pause(s);
            }),
            screen::action_tx(&s.input_scope, |s, _| {
                crate::chat::speech::stop(s);
            }),
            screen::action_tx(&s.input_scope, |s, _| {
                let _ = crate::chat::speech::toggle_conversation_mode(s);
            }),
        ));
    }

    None
}
