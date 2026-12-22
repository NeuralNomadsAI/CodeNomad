//! Direct channel ("Fil direct") trigger buttons and integrated inbox -> thread overlay.
use super::{
    View, active_backend, back_to_inbox, latest_unanswered_agent_message, open_thread,
    request_reload, retry_failed_message, submit_choice_reply, submit_draft_reply, unread_count,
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
    if !s.shell.direct.opened {
        s.shell.direct.opened = true;
        let has_backend = active_backend(s).is_some();
        if has_backend && (!s.shell.direct.list_loaded || s.shell.direct.list_error) {
            s.shell.direct.list_dirty = true;
        }
        if let View::Thread(id) = &s.shell.direct.view {
            if has_backend {
                s.shell.direct.thread_dirty = Some(id.clone());
            }
            tx.focus_when_shown(theme::BACK_KEY, tx.focus_visible());
        } else {
            tx.focus_when_shown(theme::CLOSE_KEY, tx.focus_visible());
        }
        tx.instant();
    }
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    s.shell.direct.opened = false;
    s.shell.direct.thread_in_flight = None;
    s.shell.direct.rendered_last_message.borrow_mut().take();
    s.shell.direct.read_wake_sent.borrow_mut().take();
    let anchor = anchor_key(s);
    tx.return_focus(anchor, tx.focus_visible());
    tx.instant();
}

fn anchor_key(s: &State) -> &'static str {
    crate::shell::tab_strip_menu::anchor_or(s, theme::ANCHOR)
}

pub(crate) fn layers(s: &State, output: &mut Vec<El>) {
    if !s.shell.direct.opened {
        return;
    }
    let scope = s.input_scope.clone();
    let rtl = rune_theme_codenomad::catalogue::direction(crate::strings::locale()) == "rtl";
    match &s.shell.direct.view {
        View::Inbox => render_inbox(s, &scope, rtl, output),
        View::Thread(thread_id) => render_thread(s, thread_id, &scope, rtl, output),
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

fn render_inbox(s: &State, scope: &std::rc::Rc<()>, rtl: bool, output: &mut Vec<El>) {
    s.shell.direct.rendered_last_message.borrow_mut().take();
    let unread_chip =
        crate::shell::tab_strip_menu::exact_unread_badge(unread_count(s), "direct.unread");
    let labels = [
        (theme::Filter::All, t("direct.filter.all")),
        (theme::Filter::NeedsReply, t("direct.filter.needsReply")),
    ];
    let toolbar = Some(theme::filter_bar(
        t("direct.filter.label"),
        s.shell.direct.filter,
        labels,
        {
            let scope = scope.clone();
            move |s: &mut State, filter, tx| {
                if s.current_scope(&scope) {
                    s.shell.direct.filter = filter;
                    tx.instant();
                }
            }
        },
    ));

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

    let body_items = if s.shell.direct.is_loading_list() && filtered.is_empty() {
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
    };

    output.push(theme::panel(
        theme::PanelChrome {
            title: t("direct.title"),
            subtitle_chip: None,
            unread_badge: unread_chip,
            back_control: None,
            close_control: close_button(CloseKind::Window, t("direct.close"), close)
                .key(theme::CLOSE_KEY),
            toolbar,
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

fn render_thread(
    s: &State,
    thread_id: &str,
    scope: &std::rc::Rc<()>,
    rtl: bool,
    output: &mut Vec<El>,
) {
    let summary = s.shell.direct.threads.iter().find(|t| t.id == thread_id);
    let detail = s.shell.direct.details.get(thread_id);
    let title = detail
        .map(|d| thread_display_title(&d.title, d.label.as_deref()))
        .or_else(|| summary.map(|t| thread_display_title(&t.title, t.label.as_deref())))
        .unwrap_or_else(|| t("direct.title"));
    let label = detail
        .and_then(|d| d.label.as_deref())
        .or_else(|| summary.and_then(|t| t.label.as_deref()));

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
                .map(|msg| build_message_card(msg, agent_author, active_ask_id, sending, scope))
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
    let footer = Some(theme::reply_footer(
        input,
        t("direct.reply.send"),
        send_disabled,
        send_err,
        screen::action_tx(scope, submit_draft_reply),
    ));

    let back = Some(theme::back_button(
        t("direct.back"),
        screen::action_tx(scope, back_to_inbox),
    ));

    output.push(theme::panel(
        theme::PanelChrome {
            title,
            subtitle_chip: label,
            unread_badge: None,
            back_control: back,
            close_control: close_button(CloseKind::Window, t("direct.close"), close)
                .key(theme::CLOSE_KEY),
            toolbar: None,
            footer,
            stick_bottom: true,
        },
        body_items,
        s.shell.direct.viewport,
        rtl,
        &s.shell.direct.floating,
        on_drag(scope),
        on_resize(scope),
        close,
        Some(Box::new(screen::action_tx(scope, back_to_inbox))),
    ));
}

fn build_message_card(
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
    let kind_badge = if from_user {
        None
    } else {
        match msg.kind {
            MessageKind::Question => Some(t("direct.badge.question")),
            MessageKind::Decision => Some(t("direct.badge.decision")),
            _ => None,
        }
    };
    let source_badge = msg.source_ref.as_ref().map(format_source_ref);
    let time = format_hhmm(msg.created_at);
    let delivery = msg.delivery.as_ref().map(|d| match d.status {
        DeliveryStatus::Pending => (theme::DeliveryTone::Pending, t("direct.delivery.pending")),
        DeliveryStatus::Delivered => (
            theme::DeliveryTone::Delivered,
            t("direct.delivery.delivered"),
        ),
        DeliveryStatus::Failed => (theme::DeliveryTone::Failed, t("direct.delivery.failed")),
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

    theme::message_card(theme::MessageCard {
        id: &msg.id,
        from_user,
        author,
        kind_badge,
        source_badge,
        body: &msg.text,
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

fn format_source_ref(source: &SourceRef) -> String {
    let short_id: String = source.id.chars().take(12).collect();
    if source.kind == "mission-run" {
        format!("{} · {short_id}", t("direct.source.missionRun"))
    } else {
        format!("{} · {short_id}", source.kind)
    }
}

fn format_hhmm(epoch_ms: u64) -> String {
    if epoch_ms == 0 {
        return String::new();
    }
    #[cfg(target_arch = "wasm32")]
    {
        let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(epoch_ms as f64));
        if date.get_time().is_nan() {
            return String::new();
        }
        format!("{:02}:{:02}", date.get_hours(), date.get_minutes())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let secs = (epoch_ms / 1000) as i64;
        if let Some((_, _, _, hours, minutes)) = codenomad_host_process::local_clock(secs) {
            format!("{hours:02}:{minutes:02}")
        } else {
            let total_minutes = (epoch_ms / 60_000) % (24 * 60);
            format!("{:02}:{:02}", total_minutes / 60, total_minutes % 60)
        }
    }
}
