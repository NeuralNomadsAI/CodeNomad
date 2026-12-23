//! Direct channel ("Fil direct") trigger buttons, native window view, and overlay panel.
use super::{
    View, active_backend, back_to_inbox, call, forms, latest_unanswered_agent_message, open_thread,
    request_reload, retry_failed_message, submit_choice_reply, submit_draft_reply, talk,
    unread_count, window,
};
use crate::{State, screen, strings::t};
use codenomad_client::direct::{DeliveryStatus, DirectMessage, MessageKind, Sender, SourceRef};
use rune::{El, Tx};
use rune_theme_codenomad::{
    layout,
    shell::direct as theme,
    window_control::{CloseKind, close_button},
};

pub(crate) fn entry(s: &State, touch: bool, skip_tab: bool) -> El {
    entry_with(s, touch, skip_tab, false)
}

pub(crate) fn direct_entry(s: &State, touch: bool, skip_tab: bool) -> El {
    entry_with(s, touch, skip_tab, true)
}

fn entry_with(s: &State, touch: bool, skip_tab: bool, compact: bool) -> El {
    let count = crate::shell::tab_strip_menu::unread_badge(unread_count(s), "direct.unread");
    let open_now = s.shell.direct.opened;
    theme::trigger(
        t("direct.title"),
        count,
        open_now,
        touch,
        skip_tab,
        compact,
        |s: &mut State, tx: &mut Tx| {
            crate::shell::Panels::dismiss_outside(s, tx);
            if s.shell.direct.opened {
                close(s, tx);
            } else {
                open_inbox(s, tx);
            }
        },
    )
}

pub(crate) fn open_inbox(s: &mut State, tx: &mut Tx) {
    let was_open = s.shell.direct.opened;
    if !was_open {
        s.shell.direct.opened = true;
        let has_backend = active_backend(s).is_some();
        if has_backend && (!s.shell.direct.list_loaded || s.shell.direct.list_error) {
            s.shell.direct.list_dirty = true;
        }
        if let View::Thread(id) = &s.shell.direct.view
            && has_backend
        {
            s.shell.direct.thread_dirty = Some(id.clone());
        }
    }
    if window::available(s) {
        window::open_or_focus(s, tx);
        tx.instant();
        return;
    }
    if !was_open {
        if matches!(s.shell.direct.view, View::Thread(_)) {
            tx.focus_when_shown(theme::BACK_KEY, tx.focus_visible());
        } else {
            tx.focus_when_shown(theme::CLOSE_KEY, tx.focus_visible());
        }
        tx.instant();
    }
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    let hosted_native = window::available(s);
    s.shell.direct.opened = false;
    s.shell.direct.thread_in_flight = None;
    s.shell.direct.rendered_last_message.borrow_mut().take();
    s.shell.direct.read_wake_sent.borrow_mut().take();
    if hosted_native {
        window::hide(s);
    } else {
        let anchor = anchor_key(s);
        tx.return_focus(anchor, tx.focus_visible());
    }
    tx.instant();
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn close_from_native(s: &mut State, tx: &mut Tx) {
    s.shell.direct.opened = false;
    s.shell.direct.thread_in_flight = None;
    s.shell.direct.rendered_last_message.borrow_mut().take();
    s.shell.direct.read_wake_sent.borrow_mut().take();
    tx.instant();
}

fn anchor_key(s: &State) -> &'static str {
    crate::shell::tab_strip_menu::anchor_or(s, theme::ANCHOR)
}

pub(crate) fn layers(s: &State, output: &mut Vec<El>) {
    if !s.shell.direct.opened {
        call::dock(s, output);
        return;
    }
    if window::is_hosting(s) {
        return;
    }
    let scope = s.input_scope.clone();
    let rtl = rune_theme_codenomad::catalogue::direction(crate::strings::locale()) == "rtl";
    match &s.shell.direct.view {
        View::Inbox => render_inbox_overlay(s, &scope, rtl, output),
        View::Thread(thread_id) => render_thread_overlay(s, thread_id, &scope, rtl, output),
    }
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn render_native_window(s: &State) -> El {
    let scope = s.input_scope.clone();
    let (content, on_escape) = match &s.shell.direct.view {
        View::Inbox => {
            s.shell.direct.rendered_last_message.borrow_mut().take();
            let toolbar = Some(build_filter_toolbar(s, &scope));
            let items = build_inbox_items(s, &scope);
            (
                theme::single_column_body(
                    call::strip(s, &scope),
                    toolbar,
                    "direct-inbox-body",
                    items,
                    None,
                    false,
                ),
                None,
            )
        }
        View::Thread(thread_id) => {
            let (header_info, items, footer) = build_thread_parts(s, thread_id, &scope);
            let back = Some(theme::back_button(
                t("direct.back"),
                screen::action_tx(&scope, back_to_inbox),
            ));
            let header = Some(theme::thread_header(
                header_info.title,
                header_info.agent_label,
                header_info.title_is_agent,
                back,
            ));
            (
                theme::single_column_body(
                    header,
                    call::strip(s, &scope),
                    format!("direct-thread-body-{thread_id}"),
                    items,
                    Some(footer),
                    true,
                ),
                Some(
                    Box::new(screen::action_tx(&scope, escape)) as Box<dyn Fn(&mut State, &mut Tx)>
                ),
            )
        }
    };
    theme::native_frame(content, on_escape)
}

/// Escape in a thread: the microphone's words or reading first.
fn escape(s: &mut State, tx: &mut Tx) {
    if talk::escape(s) {
        tx.instant();
    } else {
        back_to_inbox(s, tx);
    }
}

fn on_drag(
    scope: &std::rc::Rc<()>,
) -> impl Fn(&mut State, rune_theme_codenomad::floating_window::WindowDrag, &mut Tx) + 'static {
    let scope = scope.clone();
    move |s: &mut State, gesture, tx: &mut Tx| {
        if s.current_scope(&scope) {
            s.shell.direct.floating.drag(gesture, tx);
        }
    }
}

fn on_resize(
    scope: &std::rc::Rc<()>,
) -> impl Fn(&mut State, rune_theme_codenomad::floating_window::WindowResize, &mut Tx) + Clone + 'static
{
    let scope = scope.clone();
    move |s: &mut State, gesture, tx: &mut Tx| {
        if s.current_scope(&scope) {
            theme::resize_width(&mut s.shell.direct.floating, gesture, tx);
        }
    }
}

fn build_filter_toolbar(s: &State, scope: &std::rc::Rc<()>) -> El {
    let labels = [
        (theme::Filter::All, t("direct.filter.all")),
        (theme::Filter::NeedsReply, t("direct.filter.needsReply")),
    ];
    theme::filter_bar(
        t("direct.filter.label"),
        s.shell.direct.filter,
        labels,
        call::button(s, scope),
        {
            let scope = scope.clone();
            move |s: &mut State, filter, tx| {
                if s.current_scope(&scope) {
                    s.shell.direct.filter = filter;
                    tx.instant();
                }
            }
        },
    )
}

fn build_inbox_items(s: &State, scope: &std::rc::Rc<()>) -> Vec<El> {
    let filtered: Vec<_> = s
        .shell
        .direct
        .threads
        .iter()
        .filter(|item| match s.shell.direct.filter {
            theme::Filter::All => true,
            theme::Filter::NeedsReply => item.needs_reply,
        })
        .collect();

    if s.shell.direct.is_loading_list() && filtered.is_empty() {
        vec![theme::status_state::<State>(
            "direct-inbox-loading",
            t("direct.loading"),
            None,
        )]
    } else if s.shell.direct.list_error && filtered.is_empty() {
        vec![theme::status_state(
            "direct-inbox-error",
            t("direct.error.load"),
            Some((
                t("direct.retry"),
                Box::new(screen::action_tx(scope, request_reload)),
            )),
        )]
    } else if filtered.is_empty() {
        let key = if s.shell.direct.filter == theme::Filter::NeedsReply {
            "direct.empty.needsReply"
        } else {
            "direct.empty"
        };
        vec![theme::status_state::<State>(
            "direct-inbox-empty",
            t(key),
            None,
        )]
    } else {
        filtered
            .into_iter()
            .map(|thread| {
                let tid = thread.id.clone();
                let preview = thread
                    .last_message
                    .as_ref()
                    .map(|m| m.text.as_str())
                    .unwrap_or("");
                let time = format_hhmm(thread.updated_at);
                let unread_aria = (thread.unread_count > 0).then(|| {
                    crate::shell::tab_strip_menu::unread_label(thread.unread_count, "direct.unread")
                });
                let scope = scope.clone();
                theme::thread_row(
                    theme::ThreadRow {
                        id: &thread.id,
                        title: thread_display_title(&thread.title, thread.label.as_deref()),
                        label: thread.label.as_deref(),
                        preview,
                        time: &time,
                        unread_count: thread.unread_count,
                        needs_reply: thread.needs_reply,
                        needs_reply_label: t("direct.badge.needsReply"),
                        unread_aria,
                    },
                    move |s: &mut State, tx| {
                        if s.current_scope(&scope) {
                            open_thread(s, tid.clone(), tx);
                        }
                    },
                )
            })
            .collect()
    }
}

struct ThreadHeaderInfo<'a> {
    title: &'a str,
    agent_label: Option<&'a str>,
    title_is_agent: bool,
}

fn split_title_and_agent<'a>(title: &'a str, label: Option<&'a str>) -> ThreadHeaderInfo<'a> {
    let trimmed_title = title.trim();
    let trimmed_label = label.map(str::trim).filter(|s| !s.is_empty());
    match (trimmed_title.is_empty(), trimmed_label) {
        (false, Some(lbl)) if lbl == trimmed_title => ThreadHeaderInfo {
            title: trimmed_title,
            agent_label: None,
            title_is_agent: true,
        },
        (false, lbl) => ThreadHeaderInfo {
            title: trimmed_title,
            agent_label: lbl,
            title_is_agent: false,
        },
        (true, Some(lbl)) => ThreadHeaderInfo {
            title: lbl,
            agent_label: None,
            title_is_agent: true,
        },
        (true, None) => ThreadHeaderInfo {
            title: t("direct.title"),
            agent_label: None,
            title_is_agent: false,
        },
    }
}

fn thread_display_title<'a>(title: &'a str, label: Option<&'a str>) -> &'a str {
    let trimmed = title.trim();
    if !trimmed.is_empty() {
        trimmed
    } else {
        label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| t("direct.title"))
    }
}

fn build_thread_parts<'a>(
    s: &'a State,
    thread_id: &str,
    scope: &std::rc::Rc<()>,
) -> (ThreadHeaderInfo<'a>, Vec<El>, El) {
    let summary = s.shell.direct.threads.iter().find(|t| t.id == thread_id);
    let detail = s.shell.direct.details.get(thread_id);
    let header_info = if let Some(d) = detail {
        split_title_and_agent(&d.title, d.label.as_deref())
    } else if let Some(t_sum) = summary {
        split_title_and_agent(&t_sum.title, t_sum.label.as_deref())
    } else {
        ThreadHeaderInfo {
            title: t("direct.title"),
            agent_label: None,
            title_is_agent: false,
        }
    };

    let sending = s.shell.direct.is_sending(thread_id);
    let body_items = if let Some(thread) = detail {
        // Record the exact last message ID displayed in this rendered frame so `mark_read`
        // never advances past what the user actually saw, and wake the loop once if unread.
        if let Some(last) = thread.messages.last() {
            *s.shell.direct.rendered_last_message.borrow_mut() =
                Some((thread.id.clone(), last.id.clone()));
            s.shell
                .direct
                .maybe_wake_for_read(thread, &last.id, &s.wake);
        } else {
            s.shell.direct.rendered_last_message.borrow_mut().take();
        }
        let agent_author = thread_agent_author(&thread.title, thread.label.as_deref());
        let active_ask_id = latest_unanswered_agent_message(thread).map(|m| m.id.as_str());
        if thread.messages.is_empty() {
            vec![theme::status_state::<State>(
                "direct-thread-empty",
                t("direct.empty"),
                None,
            )]
        } else {
            thread
                .messages
                .iter()
                .map(|msg| build_message_card(s, msg, agent_author, active_ask_id, sending, scope))
                .collect()
        }
    } else if s.shell.direct.thread_error.as_deref() == Some(thread_id) {
        s.shell.direct.rendered_last_message.borrow_mut().take();
        vec![theme::status_state(
            "direct-thread-error",
            t("direct.error.load"),
            Some((
                t("direct.retry"),
                Box::new(screen::action_tx(scope, request_reload)),
            )),
        )]
    } else {
        s.shell.direct.rendered_last_message.borrow_mut().take();
        vec![theme::status_state::<State>(
            "direct-thread-loading",
            t("direct.loading"),
            None,
        )]
    };

    let draft_ref = s
        .shell
        .direct
        .drafts
        .get(thread_id)
        .unwrap_or(&s.shell.direct.empty_draft);
    let send_disabled = sending || draft_ref.text.trim().is_empty();
    let input = layout::hinted_field(draft_ref, t("direct.reply.placeholder"))
        .label(t("direct.reply.placeholder"))
        .on_edit({
            let scope = scope.clone();
            move |s: &mut State| {
                if s.current_scope(&scope) {
                    s.shell.direct.active_draft_mut()
                } else {
                    &mut s.rejected_edit
                }
            }
        })
        .on_submit({
            let scope = scope.clone();
            move |s: &mut State, tx| {
                if s.current_scope(&scope) {
                    submit_draft_reply(s, tx);
                }
            }
        });
    let send_err = s
        .shell
        .direct
        .send_error
        .as_ref()
        .filter(|(tid, _)| tid == thread_id)
        .map(|(_, key)| t(key));
    let footer = theme::reply_footer(
        input,
        t("direct.reply.send"),
        send_disabled,
        send_err,
        screen::action_tx(scope, submit_draft_reply),
        talk::button(s, scope),
        s.shell.direct.talk.as_ref().and_then(|talk| talk.status()),
    );
    (header_info, body_items, footer)
}

fn render_inbox_overlay(s: &State, scope: &std::rc::Rc<()>, rtl: bool, output: &mut Vec<El>) {
    s.shell.direct.rendered_last_message.borrow_mut().take();
    let unread_chip =
        crate::shell::tab_strip_menu::exact_unread_badge(unread_count(s), "direct.unread");
    let toolbar = Some(build_filter_toolbar(s, scope));
    let body_items = build_inbox_items(s, scope);

    output.push(theme::panel(
        theme::PanelChrome {
            title: t("direct.title"),
            agent_label: None,
            title_is_agent: false,
            unread_badge: unread_chip,
            back_control: None,
            close_control: close_button(CloseKind::Window, t("direct.close"), close)
                .key(theme::CLOSE_KEY),
            toolbar,
            call: call::strip(s, scope),
            body_key: "direct-inbox-body".into(),
            footer: None,
            stick_bottom: false,
        },
        body_items,
        s.shell.direct.viewport,
        rtl,
        &s.shell.direct.floating,
        on_drag(scope),
        on_resize(scope),
        close,
        None,
    ));
}

fn render_thread_overlay(
    s: &State,
    thread_id: &str,
    scope: &std::rc::Rc<()>,
    rtl: bool,
    output: &mut Vec<El>,
) {
    let (header_info, body_items, footer) = build_thread_parts(s, thread_id, scope);
    let back = Some(theme::back_button(
        t("direct.back"),
        screen::action_tx(scope, back_to_inbox),
    ));

    output.push(theme::panel(
        theme::PanelChrome {
            title: header_info.title,
            agent_label: header_info.agent_label,
            title_is_agent: header_info.title_is_agent,
            unread_badge: None,
            back_control: back,
            close_control: close_button(CloseKind::Window, t("direct.close"), close)
                .key(theme::CLOSE_KEY),
            toolbar: None,
            call: call::strip(s, scope),
            body_key: format!("direct-thread-body-{thread_id}"),
            footer: Some(footer),
            stick_bottom: true,
        },
        body_items,
        s.shell.direct.viewport,
        rtl,
        &s.shell.direct.floating,
        on_drag(scope),
        on_resize(scope),
        close,
        Some(Box::new(screen::action_tx(scope, escape))),
    ));
}

fn build_message_card(
    s: &State,
    msg: &DirectMessage,
    agent_author: &str,
    active_ask_id: Option<&str>,
    sending: bool,
    scope: &std::rc::Rc<()>,
) -> El {
    let from_user = msg.sender == Sender::User;
    let author = if from_user {
        t("messageItem.speaker.you")
    } else {
        agent_author
    };
    let card = msg.form.as_ref();
    let kind_badge = if from_user {
        None
    } else if let Some(settled) = card.and_then(forms::settled_badge) {
        Some(settled)
    } else {
        match msg.kind {
            MessageKind::Question => Some(t("direct.badge.question")),
            MessageKind::Decision => Some(t("direct.badge.decision")),
            _ => None,
        }
    };
    let source_badge = msg.source_ref.as_ref().map(format_source_ref);
    let time = format_hhmm(msg.created_at);
    let delivery = msg.delivery.as_ref().and_then(|d| match d.status {
        DeliveryStatus::Failed => Some((theme::DeliveryTone::Failed, t("direct.delivery.failed"))),
        DeliveryStatus::Pending | DeliveryStatus::Delivered => None,
    });
    let is_failed = msg
        .delivery
        .as_ref()
        .is_some_and(|d| d.status == DeliveryStatus::Failed);
    let (retry_label, on_retry): (Option<&str>, Option<Box<dyn Fn(&mut State, &mut Tx)>>) =
        if from_user && is_failed {
            let tid = msg.thread_id.clone();
            let retry_msg = msg.clone();
            let scope = scope.clone();
            (
                Some(t("direct.retry")),
                Some(Box::new(move |s: &mut State, tx: &mut Tx| {
                    if s.current_scope(&scope) {
                        retry_failed_message(s, tid.clone(), retry_msg.clone(), tx);
                    }
                })),
            )
        } else {
            (None, None)
        };

    let choices = if !from_user && active_ask_id == Some(msg.id.as_str()) {
        msg.choices
            .iter()
            .map(|c| {
                let tid = msg.thread_id.clone();
                let mid = msg.id.clone();
                let cid = c.id.clone();
                let clabel = c.label.clone();
                let sref = msg.source_ref.clone();
                let scope = scope.clone();
                theme::ChoiceAction {
                    id: c.id.clone(),
                    label: c.label.clone(),
                    disabled: sending,
                    invoke: Box::new(move |s: &mut State, tx: &mut Tx| {
                        if s.current_scope(&scope) {
                            submit_choice_reply(
                                s,
                                tid.clone(),
                                mid.clone(),
                                cid.clone(),
                                clabel.clone(),
                                sref.clone(),
                                tx,
                            );
                        }
                    }),
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let answered = card.and_then(forms::answered_text);
    theme::message_card(theme::MessageCard {
        id: &msg.id,
        from_user,
        author,
        kind_badge,
        source_badge,
        body: answered.as_deref().unwrap_or(&msg.text),
        form: card.and_then(|card| forms::view(s, &msg.thread_id, card, scope)),
        time: &time,
        delivery,
        retry_label,
        retry_disabled: sending,
        on_retry,
        choices,
    })
}

fn thread_agent_author<'a>(title: &'a str, label: Option<&'a str>) -> &'a str {
    label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let trimmed = title.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .unwrap_or_else(|| t("missions.control.execution.agent"))
}

fn format_source_ref(source: &SourceRef) -> String {
    let short_id: String = source.id.chars().take(12).collect();
    if source.kind == "mission-run" {
        format!("{} · {short_id}", t("direct.source.missionRun"))
    } else {
        format!("{} · {short_id}", source.kind)
    }
}

fn format_hhmm(epoch_ms: u64) -> String {
    let mins = (epoch_ms / 60_000) % (24 * 60);
    format!("{:02}:{:02}", mins / 60, mins % 60)
}
