mod attachments;
mod editor;
mod input;
mod overlays;
mod thinking;

pub(super) use super::selectors::agent_menu_eligible;
pub(crate) use super::selectors::{
    open_agent_selector, open_model_selector, open_thinking_selector,
};
pub(crate) use attachments::device_chip;
#[cfg(test)]
pub(crate) use input::enter_shell_from_edit;
pub(crate) use input::{changed, enter_shell_mode};
pub use overlays::overlays;
pub(crate) use thinking::can_open_thinking_selector;
pub(super) use thinking::{
    active_variant_index, thinking_can_open, thinking_menu_eligible, thinking_variants,
};

pub(crate) fn can_open_model_selector(s: &State) -> bool {
    super::model_picker::can_open(s)
}

pub(crate) fn model_selector_open(s: &State) -> bool {
    super::model_picker::is_open(s)
}

pub(crate) fn close_model_selector(s: &mut State) -> bool {
    super::model_picker::close_open(s)
}

pub(crate) fn model_search_composing(s: &State) -> bool {
    super::model_picker::search_composing(s)
}

pub(crate) fn can_open_agent_selector(s: &State) -> bool {
    super::selectors::agent_can_open(s)
}

use super::can_send;
use crate::{Phase, State, screen, strings::t};
use rune::El;
use rune_theme_codenomad::{
    button::Button, composer as theme_composer, form_controls, icons, layout,
};

pub fn view(
    s: &State,
    bounds: rune_theme_codenomad::interruption::SessionLayout,
    caret_pins: crate::chat::ComposerCaretPins,
    worktree: Option<El>,
    more: El,
) -> El {
    let scope = s.input_scope.clone();
    let locale = crate::strings::locale();
    let measured_width = s.tool_diff_preferences.composer_bounds.get()[2];
    let composer_width = if measured_width.is_finite() && measured_width > 0.0 {
        measured_width
    } else {
        s.shell.width()
    };
    let show_prefix = composer_width >= theme_composer::PREFIX_HIDE_BREAKPOINT;
    let compact = composer_width < theme_composer::COMPACT_PADDING_BREAKPOINT;
    let editor = editor::editor(s, bounds, caret_pins);
    let retry = s.reader.as_ref().is_some_and(|reader| reader.can_retry());

    let mut context = theme_composer::context_row();
    let mut has_context = false;
    if let Some(worktree) = worktree {
        context = context.child(worktree);
        has_context = true;
    }
    if let Some(source) = super::pre_session::selector_source(s) {
        if has_context {
            context = context.child(theme_composer::context_divider());
        }
        context = context.child(super::selectors::agent_trigger(
            s,
            source,
            show_prefix,
            compact,
        ));
        has_context = true;

        context = context
            .child(theme_composer::context_divider())
            .child(thinking::model_trigger(
                s,
                source,
                &scope,
                locale,
                show_prefix,
                compact,
            ))
            .child(theme_composer::context_divider())
            .child(thinking::thinking_trigger(
                s,
                source,
                &scope,
                locale,
                show_prefix,
                compact,
            ));
    }
    if crate::git::placement_hold(s).is_some() {
        if has_context {
            context = context.child(theme_composer::context_divider());
        }
        context = context.child(
            layout::button_tx(
                t("sessionList.loadError.retry"),
                s.screen.launcher().is_some_and(|launcher| launcher.pending),
                screen::action_tx(&scope, |s, _| crate::launcher::placement::retry(s)),
            )
            .key("placement-retry"),
        );
        has_context = true;
    }
    if !s.composer.shell_mode && s.composer.picker.command_unavailable(&s.draft.text) {
        if has_context {
            context = context.child(theme_composer::context_divider());
        }
        context = context.child(
            Button::ghost(t("rune.refresh"))
                .icon(&icons::REFRESH_CW)
                .help(t("rune.refresh"))
                .key("refresh-command-catalogue")
                .on_press_tx(screen::action_tx(&scope, |s, _| {
                    s.composer.picker.refresh_commands(&s.reads, &s.wake);
                }))
                .build(),
        );
        has_context = true;
    }
    if s.composer.attachments_missing {
        if has_context {
            context = context.child(theme_composer::context_divider());
        }
        context = context.child(
            layout::button_tx(
                t("rune.attachments_keep_text"),
                false,
                screen::action_tx(&scope, |s, tx| {
                    s.composer.attachments_missing = false;
                    s.composer
                        .draft
                        .attachments
                        .retain(|part| matches!(part, super::draft::Attachment::Pasted { .. }));
                    super::draft_changed(s, tx);
                }),
            )
            .key("keep-draft-text")
            .description_static(t("rune.attachments_missing")),
        );
    }

    let reading_badge = s.composer.device.busy().then(|| {
        rune_theme_codenomad::chip::status_badge(t("promptInput.attachFiles.reading"))
            .key("composer-reading-files")
    });
    let stop_active = s.phase == Phase::Streaming && s.agent.is_some();
    let stop_disabled = !stop_active || s.agent.as_ref().is_some_and(|agent| agent.stopping);
    let stop_button = theme_composer::stop_button(
        t("rune.stop"),
        t("promptInput.stopSession.ariaLabel"),
        t("promptInput.stopSession.title"),
        stop_disabled,
        screen::action_tx(&scope, super::actions::interrupt),
    );

    let send_aria = t(
        if !s.composer.shell_mode && s.phase.running() && crate::settings::queues_follow_ups(s) {
            "promptInput.send.queueAriaLabel"
        } else {
            "promptInput.send.ariaLabel"
        },
    );
    let send_disabled = !can_send(s) && !super::speech::awaits_words(s);
    let (send_label, send_description) = if s.composer.shell_mode {
        (t("promptInput.send.ariaLabel"), None)
    } else {
        (t("promptInput.overlay.send"), Some(send_aria))
    };
    let send_button = theme_composer::send_button(
        send_label,
        send_description,
        crate::settings::with_shortcut_label(s, send_aria, super::shortcuts::Action::Send.id()),
        s.composer.shell_mode,
        send_disabled,
        screen::action_tx(&scope, super::actions::send_button),
    )
    // From an older page nothing leaves: the field keeps the caret, a phone its keyboard.
    .preserve_focus_on_press(s.history_detached);
    let voice_button = match s.composer.voice.mode {
        super::speech::Mode::Off => None,
        super::speech::Mode::Dictation => Some(super::speech::button(s)),
        super::speech::Mode::Conversation => Some(super::live_voice::footer_button(s)),
    };
    let footer = theme_composer::footer_bar(
        context,
        theme_composer::trailing_actions(
            reading_badge,
            voice_button,
            more,
            stop_button,
            send_button,
            None,
        ),
    );

    let mut body = theme_composer::container_base(t("rune.prompt"))
        .children(s.status_permissions.confirmation(&s.input_scope))
        .children(super::speech::recovery_banner(s))
        .children(super::speech::error_notice(s));
    if let Some(section) = attachments::section(s, &scope, locale) {
        body = body.child(section);
    }
    let composer_body = body
        .children(super::speech::heard_line(s))
        .child(theme_composer::editor_slot_focusable(
            editor,
            s.draft.focused,
            s.composer.shell_mode,
            screen::action_tx(&scope, |s, tx| {
                if !s.composer_editing_locked() {
                    tx.focus("composer", false);
                }
            }),
        ))
        .child(footer)
        .children(
            crate::launcher::opencode_update::above_conversation(s)
                .map(|notice| theme_composer::notice_slot("composer-opencode-update-slot", notice)),
        )
        .children(
            // A history that can never be read says why above the transcript: no retry here.
            ((retry || (s.history_error && s.phase != Phase::Failed))
                && crate::timeline::history_unreadable(s).is_none())
            .then(|| {
                let label = t(if s.paging {
                    "rune.loading"
                } else {
                    "sessionList.loadError.retry"
                });
                let busy = s.paging
                    || s.phase == Phase::Failed
                    || !retry && (s.phase.reconnecting() || s.stream_offline);
                theme_composer::notice_slot(
                    "composer-history-retry-slot",
                    layout::button_tx(
                        label,
                        busy,
                        screen::action_tx(
                            &scope,
                            if retry {
                                crate::chat::reader::retry
                            } else {
                                crate::request_older
                            },
                        ),
                    )
                    .key("older"),
                )
            }),
        )
        .children(s.composer.builtin_slash.notice.as_ref().map(|notice| {
            theme_composer::notice_slot(
                "composer-slash-notice-slot",
                form_controls::field_error("composer-slash-notice", notice),
            )
        }))
        .children(s.composer.device.notice.as_ref().map(|notice| {
            theme_composer::dismissible_notice_slot(
                "composer-device-notice-slot",
                form_controls::field_error("composer-device-notice", notice),
                "composer-device-notice-dismiss",
                t("toolCall.question.actions.dismiss"),
                screen::action_tx(&scope, |s, tx| {
                    s.composer.device.clear_notice();
                    tx.focus("composer", false);
                }),
            )
        }))
        .children(s.composer.attachments_missing.then(|| {
            theme_composer::notice_slot(
                "composer-attachments-missing-slot",
                form_controls::field_error(
                    "composer-attachments-missing",
                    t("rune.attachments_missing"),
                ),
            )
        }))
        .children(s.composer.send_error.then(|| {
            theme_composer::notice_slot(
                "composer-send-error-slot",
                form_controls::field_error("composer-send-error", t("promptInput.send.errorTitle")),
            )
        }))
        .children(
            (s.composer.unconfirmed_id().is_some()
                || super::has_unconfirmed(s)
                || super::prompt_receipts_full(s)
                || super::actions::command_held(s))
            .then(|| {
                use super::actions::recover_draft;
                let key = "composer-unconfirmed-notice-slot";
                let receipt = recover_draft::receipt(s);
                let status = receipt
                    .as_deref()
                    .and_then(|id| recover_draft::status(s, id));
                let alert = form_controls::field_error(
                    "composer-unconfirmed-notice",
                    t(status.unwrap_or("missionsPanel.action.requestUpdateUncertain")),
                );
                if let Some(id) = receipt {
                    let warning = t("promptInput.send.keepDraftWarning");
                    let action = layout::explained_button_tx(
                        t("promptInput.send.keepDraft"),
                        !recover_draft::enabled(s, &id),
                        screen::action_tx(&scope, move |s, tx| recover_draft::start(s, &id, tx)),
                    )
                    .key("composer-keep-unconfirmed-draft")
                    .description(warning)
                    .help(warning);
                    theme_composer::notice_action_slot(key, alert, action)
                } else {
                    theme_composer::notice_slot(key, alert)
                }
            }),
        )
        .child(super::selectors::resize_handle(s));
    rune_theme_codenomad::live_voice::stack_above_composer(
        super::live_voice::view(s),
        composer_body,
    )
}
