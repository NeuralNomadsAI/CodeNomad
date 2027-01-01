use crate::{Phase, State, agent_view, chat, git, strings::t, transcript};
use rune::{Cx, El};
use rune_theme_codenomad::{
    empty_state::{self, EmptyStateCopy},
    interruption, layout,
    layout::Layout,
};

fn history_loading() -> El {
    let loading = t("history.navigation.loading");
    rune_theme_codenomad::shell::loading_conversation(loading)
}

fn branded_empty_state(s: &State, cx: &Cx<State>, no_session: bool, viewport_key: &str) -> El {
    let width = cx
        .layout_size("session-stack")
        .map(|size| size[0])
        .filter(|w| w.is_finite() && *w > 0.0)
        .unwrap_or_else(|| s.shell.width());
    let narrow = crate::breakpoints::is_narrow_viewport(width);
    let viewport_height = cx
        .layout_size(viewport_key)
        .map(|size| size[1])
        .filter(|h| h.is_finite() && *h > 0.0);
    empty_state::branded(
        EmptyStateCopy {
            logo_alt: t("messageSection.empty.logoAlt"),
            brand_title: t("messageSection.empty.brandTitle"),
            title: t("messageSection.empty.title"),
            description: t(if no_session {
                "instanceShell.empty.description"
            } else {
                "messageSection.empty.description"
            }),
            tip_command_palette: t("messageSection.empty.tips.commandPalette"),
            tip_ask_about_codebase: t("messageSection.empty.tips.askAboutCodebase"),
            tip_attach_files_prefix: t("messageSection.empty.tips.attachFilesPrefix"),
        },
        narrow,
        viewport_height,
    )
}

fn session_is_empty(s: &State) -> bool {
    let failed = s.phase == Phase::Failed || {
        #[cfg(target_arch = "wasm32")]
        {
            matches!(s.phase, Phase::WorkspaceMissing | Phase::RestoreFailed)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            false
        }
    };
    !awaiting_first_window(s)
        && !s.paging
        && !s.history_error
        && !failed
        && !s.can_older
        && !s.history_detached
        // Only a conversation known to be empty says so.
        && s.reader.as_ref().is_none_or(|reader| {
            !reader.can_retry() && (reader.has_visible_window() || reader.has_empty_preview())
        })
        && s.transcript_display
            .messages
            .visible(&s.messages)
            .is_empty()
        && s.transcript_display.queue.items().is_empty()
}

pub(super) fn awaiting_first_window(s: &State) -> bool {
    if s.reader
        .as_ref()
        .is_some_and(crate::chat::reader::Reader::has_empty_preview)
    {
        return false;
    }
    s.phase == Phase::Loading
        || (s.messages.is_empty()
            && !s.history_error
            && s.phase != Phase::Failed
            // Nothing comes for a gone workspace or a signed-out server.
            && !s.phase.workspace_dead()
            && !s.screen.launcher().is_some_and(|launcher| {
                launcher.authentication_required && !launcher.renewing_managed_session()
            })
            && s.reader
                .as_ref()
                .is_some_and(|reader| !reader.has_visible_window()))
}

pub(crate) fn no_session_view(s: &State, cx: &mut Cx<State>) -> El {
    let visible_viewport = cx
        .layout_size("session-shell")
        .or_else(|| cx.layout_size("session-stack"))
        .map(|size| size[1]);
    let reference_height =
        interruption::reference_viewport_height(cx, visible_viewport, cfg!(mobile));
    s.composer
        .set_resize_viewport_height(reference_height.or(visible_viewport));
    let layout = interruption::session_layout_with_height(
        cx,
        false,
        false,
        false,
        false,
        false,
        false,
        None,
        reference_height,
        s.composer.height_ratio,
        None,
    );
    let (more, menu) = s.composer.menu_view(s);
    let mut overlays = Vec::new();
    overlays.extend(menu);
    let scroll_stack = layout.scrolls_stack();
    let (caret_pins, caret_probe) =
        chat::ToolDiffPreferences::composer_caret_plan(s, cx, scroll_stack);
    let body = interruption::session_surface(layout)
        .children(caret_probe)
        .child(
            interruption::scroll_region()
                .key("no-session-empty-viewport")
                .role("region")
                .label(t("settings.voice.conversation.title"))
                .children(crate::launcher::view::moved_conversation(s))
                .child(branded_empty_state(
                    s,
                    cx,
                    true,
                    "no-session-empty-viewport",
                ))
                .hover_scrollbar(),
        )
        .child(s.composer.view(s, layout, caret_pins, None, more));
    let body = interruption::session_viewport(layout, body);
    layout::with_overlays(body, overlays)
}

/// Renders Frame 0 immediately on session click while server placement confirms:
/// - Warm sessions render their hydrated viewport rows (or empty state) synchronously inside
///   the real reading surface with zero black flash and zero streaming reflow.
/// - Cold sessions render a non-black progressive loading skeleton inside the reading surface
///   plus the inert composer frame at the bottom.
pub(crate) fn pending_selection_view(s: &State, cx: &mut Cx<State>) -> El {
    let visible_viewport = cx
        .layout_size("session-shell")
        .or_else(|| cx.layout_size("session-stack"))
        .map(|size| size[1]);
    let reference_height =
        interruption::reference_viewport_height(cx, visible_viewport, cfg!(mobile));
    s.composer
        .set_resize_viewport_height(reference_height.or(visible_viewport));
    let layout = interruption::session_layout_with_height(
        cx,
        false,
        false,
        false,
        false,
        false,
        false,
        None,
        reference_height,
        s.composer.height_ratio,
        None,
    );
    let touch = super::message_actions::touch_input(s, cx.touch_controls());
    let history = interruption::history(layout)
        .role("region")
        .label(t("settings.voice.conversation.title"));
    let history = if let Some((warm, candidate)) = crate::launcher::pending_warm_preview(s) {
        let history = history.inert();
        if warm.messages.is_empty() && !warm.can_older {
            history.child(branded_empty_state(s, cx, false, "history"))
        } else {
            history.child(transcript::rows_for_preview(s, warm, candidate, touch))
        }
    } else {
        history.child(history_loading())
    };
    let surface = interruption::session_surface(layout)
        .child(layout::thin_scroll_bar(history))
        .child(rune_theme_codenomad::shell::pending_composer_shell(layout));
    interruption::session_viewport(layout, surface)
}

pub(crate) fn chat_view(s: &State, cx: &mut Cx<State>) -> El {
    s.transcript_display.timeline.backfill.note_rendered();
    let showing_web = crate::preview::is_showing_for_active_session(s);
    let preview_width = cx
        .layout_size("session-stack")
        .map_or(s.shell.width(), |size| size[0]);
    let compact_preview = rune_theme_codenomad::web_preview::compact_toolbar(preview_width);
    let expanded = interruption_expanded(s) || (showing_web && s.composer.live_voice.is_open());
    let visible_viewport = cx
        .layout_size("session-shell")
        .or_else(|| cx.layout_size("session-stack"))
        .map(|size| size[1]);
    let reference_height =
        interruption::reference_viewport_height(cx, visible_viewport, cfg!(mobile));
    s.composer
        .set_resize_viewport_height(reference_height.or(visible_viewport));
    let composer_width = cx
        .layout_size("session-composer")
        .or_else(|| cx.layout_size("session-stack"))
        .map(|size| size[0])
        .filter(|w| w.is_finite() && *w > 0.0)
        .unwrap_or_else(|| s.shell.width());
    let mut overlays = Vec::new();
    let worktree = git::placement(s).and_then(|_| {
        let locale = crate::strings::locale();
        let prefix = rune_theme_codenomad::catalogue::format(
            locale,
            "sessionList.worktree.tooltip",
            &[("worktree", "")],
        )
        .trim()
        .to_owned();
        git::session_worktree(
            s,
            &rune_theme_codenomad::composer::WorktreeBarContext {
                prefix,
                show_prefix: composer_width
                    >= rune_theme_codenomad::composer::PREFIX_HIDE_BREAKPOINT,
                compact_icon_only: composer_width
                    < rune_theme_codenomad::composer::COMPACT_PADDING_BREAKPOINT,
            },
        )
    });
    let touch = super::message_actions::touch_input(s, cx.touch_controls());
    overlays.extend(super::media::preview(s, cx.is_reduced_motion()));
    super::message_actions::overlays(s, &mut overlays, touch);
    let has_controls =
        !s.shell.header_mounted(s) && crate::settings::transcript_filters::available(s);
    let controls = if has_controls {
        crate::settings::transcript_filters::overlay(
            s,
            &mut overlays,
            layout::touch_controls(),
            0.0,
        );
        crate::settings::transcript_filters::trigger(s, layout::touch_controls()).map(|button| {
            layout::action_row()
                .key("transcript-controls")
                .child(button)
        })
    } else {
        Some(
            rune_theme_codenomad::shell::transcript_filters::empty_controls_placeholder()
                .key("transcript-controls"),
        )
    };
    let queue_error = super::queue::error(s);
    let has_restore_error = queue_error.is_some();
    let restore: Vec<El> = super::message_actions::restore(s)
        .chain(super::queue::recovery(s))
        .chain(queue_error)
        .collect();
    let has_restore =
        s.transcript_display.messages.has_restore() || s.transcript_display.queue.has_saved_edit();
    let timeline_notice = crate::timeline::notice_key(s);
    let layout = rune_theme_codenomad::interruption::session_layout_with_height(
        cx,
        expanded,
        s.agent.is_some(),
        s.attachments.error,
        has_controls,
        has_restore,
        has_restore_error,
        timeline_notice,
        reference_height,
        s.composer.height_ratio,
        showing_web
            .then(|| rune_theme_codenomad::web_preview::minimum_session_height(compact_preview)),
    );
    let (more, menu) = s.composer.menu_view(s);
    overlays.extend(menu);
    let scroll_stack = layout.scrolls_stack();
    let stack_scroll = s.tool_diff_preferences.stack_scroll.clone();
    let (caret_pins, caret_probe) =
        chat::ToolDiffPreferences::composer_caret_plan(s, cx, scroll_stack);
    let surface = crate::scroll_hover::track_other_scroller_hover(
        rune_theme_codenomad::interruption::session_surface(layout)
            .drawn_rect_into(s.transcript_display.tool_clock.stack_bounds())
            .on_scroll_offset(move |at| {
                stack_scroll.set((at.offset[1], at.max[1]));
            })
            .on_layout_tx(move |s: &mut State, rect, tx| {
                let preview_changed = crate::preview::measure_session_stack(s, rect);
                if !s.screen.is_launcher() {
                    chat::ToolDiffPreferences::stack_layout(s, rect, scroll_stack, tx);
                } else {
                    tx.live_only();
                }
                if preview_changed {
                    tx.instant();
                }
            }),
        crate::scroll_hover::HOVER_SESSION_STACK,
    );
    chat::reading::probe_resuming_scroll(s, cx);
    let surface = if s.agent.is_some() {
        surface.on_key(|s: &mut State, event, tx| {
            if !s.screen.is_launcher()
                && event.key == rune::Key::Tab
                && !event.mods.ctrl
                && !event.mods.cmd
                && !event.mods.alt
            {
                tx.wake_after(std::time::Duration::ZERO);
            }
            false
        })
    } else {
        surface
    };
    let surface = if s
        .tool_diff_preferences
        .watch_stack_wheel(scroll_stack, s.revision)
    {
        surface.on_wheel(move |s: &mut State, ev, tx| {
            chat::ToolDiffPreferences::stack_wheel(s, ev.dy, tx)
        })
    } else {
        surface
    };
    let body = super::tools::duration::observe_clip(
        s,
        surface
            .children(caret_probe)
            .children(chat::ToolDiffPreferences::agent_focus_probe(
                s,
                cx,
                scroll_stack,
            ))
            .children(chat::reading::wheel_restore_probe(s, cx))
            .children(chat::reading::long_reply_probe(s))
            .children(chat::reading::jump_commit_probe(s))
            .children(controls)
            .children(restore)
            .child(s.shell.reader(s, cx, layout, compact_preview, || {
                let empty = session_is_empty(s);
                let history = super::tools::duration::observe_clip(
                    s,
                    rune_theme_codenomad::interruption::history(layout)
                        .role("region")
                        .label(crate::strings::t("settings.voice.conversation.title"))
                        .drawn_rect_into(&s.tool_diff_preferences.history_bounds)
                        .children(super::receipts::session(s))
                        .children(
                            (s.messages.is_empty() && awaiting_first_window(s))
                                .then(history_loading),
                        )
                        .children(empty.then(|| branded_empty_state(s, cx, false, "history")))
                        .child(
                            transcript::rows(s, touch)
                                .drawn_rect_into(s.transcript_display.reading().rows_bounds())
                                // A send leaves the keyboard on the conversation: a click says
                                // it is used there. On the rows, where Space still scrolls.
                                .chain_on_background_press(|s: &mut State| {
                                    s.composer.forget_focus()
                                }),
                        ),
                );
                let history = super::selection::attach(s, cx, history, &mut overlays);
                crate::timeline::transcript_area(
                    s,
                    rune_theme_codenomad::layout::thin_scroll_bar(chat::reading::viewport(
                        s,
                        history,
                        scroll_stack,
                    )),
                    layout,
                )
            }))
            .children(s.shell.retry_notice(s))
            .child(
                agent_view::view(s, cx, chat::active_session(s), |id| {
                    (s.workspace_hooks.chat().session_parent_id)(s, id)
                })
                .on_layout_tx(move |s: &mut State, rect, tx| {
                    if !s.screen.is_launcher() {
                        chat::ToolDiffPreferences::agent_panel_layout(s, rect, scroll_stack, tx);
                    } else {
                        tx.live_only();
                    }
                }),
            )
            .children(chat::attachments::error(s))
            .child(
                s.composer
                    .view(s, layout, caret_pins, worktree, more)
                    .on_layout_tx(move |s: &mut State, _, tx| {
                        if !s.screen.is_launcher() {
                            chat::ToolDiffPreferences::composer_layout(s, scroll_stack, tx);
                        } else {
                            tx.live_only();
                        }
                    }),
            ),
    );
    let body = interruption::session_viewport(layout, body);
    let body = crate::timeline::wrap_session_with_rail(s, cx, body);
    crate::timeline::search::overlay(s, cx, &mut overlays);
    if s.paging {
        overlays.push(rune_theme_codenomad::timeline::navigation_status(
            crate::strings::t("history.navigation.loading"),
        ));
    }
    overlays.extend(crate::timeline::preview_overlay(s));
    rune_theme_codenomad::layout::with_overlays(body, overlays).key(crate::timeline::search::HOST)
}

fn interruption_expanded(s: &State) -> bool {
    s.agent
        .as_ref()
        .is_some_and(|a| !a.ids().is_empty() && !a.dock_collapsed)
}
