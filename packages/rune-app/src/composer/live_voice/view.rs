use std::rc::Rc;

use codenomad_client::live_voice::LiveVoiceEngine;
use rune::{El, Tx};
use rune_theme_codenomad::{
    catalogue,
    floating_window::WindowDrag,
    live_voice::{self as theme_live, ClassicBarProps, ConsentProps, DockProps, TranscriptItem},
};

use super::{
    LiveActivity, LivePhase, LiveStopReason, LiveVoice, Owner, TranscriptRole,
    availability::{
        conversation_unavailable_reason, current_session_title, is_conversation_running,
        live_unavailable_key,
    },
    session::{dismiss_inner, start_live_inner, toggle_conversation_tx},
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
    let mut changed = false;
    for owner in [Owner::Session, Owner::Direct] {
        let live = owner.live_mut(s);
        changed |= live.floating.set_host_bounds(bounds) && live.is_open();
    }
    changed
}

fn occurrence_action(
    scope: &Rc<()>,
    owner: Owner,
    occurrence: Option<Rc<()>>,
    run: impl Fn(&mut State, &mut Tx) + 'static,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    screen::action_tx(scope, move |s, tx| {
        if occurrence
            .as_ref()
            .is_some_and(|occ| owner.live(s).same_occurrence(occ))
        {
            run(s, tx);
        }
    })
}

fn drag_action(s: &State, owner: Owner) -> impl Fn(&mut State, WindowDrag, &mut Tx) + 'static {
    let scope = s.input_scope.clone();
    let occurrence = owner.live(s).occurrence();
    move |s: &mut State, gesture, tx: &mut Tx| {
        if s.current_scope(&scope)
            && occurrence
                .as_ref()
                .is_some_and(|o| owner.live(s).same_occurrence(o))
        {
            owner.live_mut(s).floating.drag(gesture, tx);
        }
    }
}

fn provider_name(engine: LiveVoiceEngine) -> &'static str {
    t(match engine {
        LiveVoiceEngine::GeminiLive => "voice.live.provider.gemini",
        LiveVoiceEngine::OpenAiRealtime => "voice.live.provider.openai",
    })
}

/// Title, audio and billing lines shown before the first call with a provider.
pub(crate) fn consent_text(engine: LiveVoiceEngine) -> (String, String, String) {
    let locale = crate::strings::locale();
    let provider = provider_name(engine);
    let company = match engine {
        LiveVoiceEngine::GeminiLive => "Google",
        LiveVoiceEngine::OpenAiRealtime => "OpenAI",
    };
    let text = |key, values: &[(&str, &str)]| catalogue::format(locale, key, values);
    (
        text("voice.live.consent.title", &[("provider", provider)]),
        text(
            "voice.live.consent.audio",
            &[("provider", provider), ("company", company)],
        ),
        text("voice.live.consent.billing", &[("company", company)]),
    )
}

/// What the call is doing, as its status line says it.
pub(crate) fn status(live: &LiveVoice) -> theme_live::CallStatus<'static> {
    let rt = live.runtime.as_ref();
    let muted = rt.is_some_and(|r| r.muted);
    let key = match live.phase {
        LivePhase::Ended(_, reason) => reason.status_key(),
        LivePhase::Starting(_) => "voice.live.status.connecting",
        LivePhase::Live(_) if muted => "voice.live.status.muted",
        LivePhase::Live(_) => match rt.map_or(LiveActivity::Listening, |r| r.activity) {
            LiveActivity::Listening if rt.is_some_and(|r| r.waiting_for_agent) => {
                "voice.live.status.waiting"
            }
            LiveActivity::Listening => "voice.live.status.listening",
            LiveActivity::Thinking => "voice.live.status.thinking",
            LiveActivity::Speaking => "voice.live.status.speaking",
        },
        LivePhase::Closed | LivePhase::Consent(_) => "voice.live.status.stopped",
    };
    theme_live::CallStatus {
        label: t(key),
        live: matches!(live.phase, LivePhase::Live(_)),
        failed: matches!(live.phase, LivePhase::Ended(_, reason) if reason.is_error()),
        muted,
        level: rt.map_or(0.0, |r| {
            r.audio.activity_level(r.playing || r.response_spoken)
        }),
    }
}

pub(crate) fn overlay(s: &State, layer: &mut Vec<El>) {
    let owner = Owner::Session;
    let compact = crate::breakpoints::is_compact_voice_width(s.shell.width());
    let viewport = s.composer.live_voice.floating.viewport();
    let locale = crate::strings::locale();
    let occ = s.composer.live_voice.occurrence();

    match s.composer.live_voice.phase {
        LivePhase::Consent(engine) => {
            let (title, audio_line, billing_line) = consent_text(engine);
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
                drag_action(s, owner),
                occurrence_action(&s.input_scope, owner, occ.clone(), |s, tx| {
                    dismiss_inner(s, Some(tx));
                }),
                occurrence_action(&s.input_scope, owner, occ, move |s, tx| {
                    if is_unavail {
                        dismiss_inner(s, Some(tx));
                        crate::settings::open_voice(s);
                    } else {
                        start_live_inner(s, engine, true, Some(tx));
                    }
                }),
            ));
        }
        LivePhase::Closed => {}
        LivePhase::Starting(_) | LivePhase::Live(_) | LivePhase::Ended(..) => dock(
            s,
            owner,
            (t("voice.live.target"), &current_session_title(s)),
            |s, tx| {
                s.composer.live_voice.save_call_memory();
                dismiss_inner(s, Some(tx));
            },
            layer,
        ),
    }
}

/// The floating window of a call: status, controls and transcript.
pub(crate) fn dock(
    s: &State,
    owner: Owner,
    (target_prefix, target_label): (&str, &str),
    close: impl Fn(&mut State, &mut Tx) + 'static,
    layer: &mut Vec<El>,
) {
    let live = owner.live(s);
    let (LivePhase::Starting(engine) | LivePhase::Live(engine) | LivePhase::Ended(engine, _)) =
        live.phase
    else {
        return;
    };
    let locale = crate::strings::locale();
    let title = catalogue::format(
        locale,
        "voice.live.title",
        &[("provider", provider_name(engine))],
    );
    let rows: Vec<TranscriptItem<'_>> = live
        .transcript
        .iter()
        .map(|row| TranscriptItem {
            id: row.id,
            role_label: t(row.role.label_key()),
            text: &row.text,
            muted: matches!(row.role, TranscriptRole::Sent | TranscriptRole::Interrupted),
        })
        .collect();
    let occ = live.occurrence();
    let scope = &s.input_scope;
    layer.push(theme_live::dock(
        DockProps {
            title: &title,
            stop_label: t("voice.live.stop"),
            close_label: t("toastHistory.close"),
            target_prefix,
            target_label,
            status: status(live),
            transcript_label: t("voice.live.transcript.label"),
            mute_label: t("voice.live.mute"),
            interrupt_label: interrupt_label(engine),
            settings_label: t("voice.live.settings"),
            active: matches!(live.phase, LivePhase::Starting(_) | LivePhase::Live(_)),
            can_interrupt: can_interrupt(live),
            compact: crate::breakpoints::is_compact_voice_width(s.shell.width()),
            viewport: live.floating.viewport(),
            rtl: catalogue::direction(locale) == "rtl",
            rows: &rows,
        },
        &live.floating,
        drag_action(s, owner),
        occurrence_action(scope, owner, occ.clone(), move |s, _| {
            let live = owner.live_mut(s);
            if matches!(live.phase, LivePhase::Starting(_) | LivePhase::Live(_)) {
                live.stop_with_reason(LiveStopReason::Stopped);
            }
        }),
        occurrence_action(scope, owner, occ.clone(), close),
        occurrence_action(scope, owner, occ.clone(), move |s, _| {
            owner.live_mut(s).toggle_mute();
        }),
        occurrence_action(scope, owner, occ.clone(), move |s, _| {
            owner.live_mut(s).interrupt(true);
        }),
        occurrence_action(scope, owner, occ, |s, _| {
            crate::settings::open_voice(s);
        }),
    ));
}

pub(crate) fn interrupt_label(engine: LiveVoiceEngine) -> &'static str {
    t(if engine == LiveVoiceEngine::GeminiLive {
        "voice.live.stopPlayback"
    } else {
        "voice.live.interrupt"
    })
}

pub(crate) fn can_interrupt(live: &LiveVoice) -> bool {
    live.runtime
        .as_ref()
        .is_some_and(|r| r.ready && (r.playing || r.response_spoken || r.response_open))
}

pub(crate) fn view(s: &State) -> Option<El> {
    let compact = crate::breakpoints::is_compact_voice_width(s.shell.width());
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
