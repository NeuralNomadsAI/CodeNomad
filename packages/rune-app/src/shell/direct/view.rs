//! Direct channel ("Fil direct") trigger buttons, native window view, and overlay panel.
use super::{
    View, active_backend, back_to_inbox, call, card, files, images,
    latest_unanswered_agent_message, open_thread, prompt, request_reload, submit_draft_reply, talk,
    unread_count, window,
};
use crate::{State, screen, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::{
    layout::Layout,
    markdown,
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
        // Closing leaves the viewer behind; other ways back open a thread, which drops it.
        s.shell.direct.images.pictures.dismiss_overlays();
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

pub(crate) fn layers(s: &State, reduced_motion: bool, output: &mut Vec<El>) {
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
        View::Thread(thread_id) => {
            render_thread_overlay(s, thread_id, &scope, rtl, output);
            output.extend(images::viewer(s, reduced_motion));
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn render_native_window(s: &State, reduced_motion: bool) -> El {
    let scope = s.input_scope.clone();
    let (content, on_escape) = match &s.shell.direct.view {
        View::Inbox => {
            s.shell.direct.rendered_last_message.borrow_mut().take();
            let toolbar = Some(build_inbox_toolbar(s, &scope));
            let items = build_inbox_items(s, &scope);
            let on_escape = (!s.shell.direct.query.text.is_empty()).then(|| {
                Box::new(screen::action_tx(&scope, inbox_escape))
                    as Box<dyn Fn(&mut State, &mut Tx)>
            });
            (
                theme::single_column_body(
                    call::strip(s, &scope),
                    toolbar,
                    "direct-inbox-body",
                    items,
                    None,
                    false,
                ),
                on_escape,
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
                other_unread_badge(s, thread_id),
                open_conversation_action(s, thread_id, &scope),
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
    let frame = theme::native_frame(content, on_escape);
    let viewer = matches!(s.shell.direct.view, View::Thread(_))
        .then(|| images::viewer(s, reduced_motion))
        .flatten();
    // Beside the frame, so that the viewer's Escape does not leave the thread.
    rune::col()
        .full_width()
        .full_height()
        .child(frame)
        .children(viewer)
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

fn inbox_escape(s: &mut State, tx: &mut Tx) {
    if !s.shell.direct.query.text.is_empty() {
        s.shell.direct.query = rune::TextEdit::new("");
        tx.instant();
    }
}

fn build_search_bar(s: &State, scope: &std::rc::Rc<()>) -> Option<El> {
    if s.shell.direct.threads.is_empty() && s.shell.direct.query.text.is_empty() {
        return None;
    }
    use rune_theme_codenomad::{
        layout,
        search_field::{FieldSize, SearchBorder, SearchField},
    };
    let edit_scope = scope.clone();
    let key_scope = scope.clone();
    Some(
        SearchField::row(
            layout::hinted_field(&s.shell.direct.query, t("direct.search.placeholder"))
                .label(t("direct.search.label"))
                .input_mode(rune::InputMode::Search)
                .autofill(rune::Autofill::Off)
                .on_edit(move |s: &mut State| {
                    if s.current_scope(&edit_scope) {
                        &mut s.shell.direct.query
                    } else {
                        &mut s.rejected_edit
                    }
                })
                .on_key(move |s: &mut State, event, tx| {
                    if event.key == rune::Key::Escape
                        && event.mods == rune::Mods::default()
                        && s.current_scope(&key_scope)
                        && !s.shell.direct.query.text.is_empty()
                    {
                        if !tx.key_repeat() {
                            s.shell.direct.query = rune::TextEdit::new("");
                            if !s.shell.touch() {
                                tx.focus("direct-inbox-search", tx.focus_visible());
                            }
                        }
                        return true;
                    }
                    false
                }),
            "direct-inbox-search",
        )
        .field_size(FieldSize::Compact)
        .clear_button(
            !s.shell.direct.query.text.is_empty(),
            t("sessionList.status.clear"),
            screen::action_tx(scope, |s, tx| {
                s.shell.direct.query = rune::TextEdit::new("");
                if !s.shell.touch() {
                    tx.focus("direct-inbox-search", tx.focus_visible());
                }
            }),
        )
        .bottom_border(SearchBorder::Row)
        .build(),
    )
}

fn build_inbox_toolbar(s: &State, scope: &std::rc::Rc<()>) -> El {
    let waiting = s
        .shell
        .direct
        .threads
        .iter()
        .filter(|t| t.needs_reply)
        .count();
    let needs_reply_label = if waiting > 0 {
        t("direct.filter.needsReplyCount").replace("{count}", &waiting.to_string())
    } else {
        t("direct.filter.needsReply").to_owned()
    };
    let labels = [
        (theme::Filter::All, t("direct.filter.all")),
        (theme::Filter::NeedsReply, needs_reply_label.as_str()),
    ];
    let filter = theme::filter_bar(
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
    );
    theme::inbox_toolbar(filter, build_search_bar(s, scope))
}

fn directory_basename(directory: &str) -> &str {
    directory
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or("")
}

fn matches_query(item: &codenomad_client::direct::DirectThreadSummary, raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    let label = item.label.as_deref().unwrap_or_default();
    let folder = directory_basename(&item.target.directory);
    let mut preview: Option<std::borrow::Cow<'_, str>> = None;
    trimmed.split_whitespace().all(|term| {
        let needle = term.to_lowercase();
        codenomad_client::contains_lowercased(&item.title, &needle)
            || codenomad_client::contains_lowercased(label, &needle)
            || codenomad_client::contains_lowercased(folder, &needle)
            || {
                let text = preview.get_or_insert_with(|| {
                    item.last_message
                        .as_ref()
                        .map(|m| m.readable_text())
                        .unwrap_or_default()
                });
                codenomad_client::contains_lowercased(text, &needle)
            }
    })
}

fn other_unread_badge(s: &State, thread_id: &str) -> Option<(String, String)> {
    let other_unread: usize = s
        .shell
        .direct
        .threads
        .iter()
        .filter(|t| t.id != thread_id)
        .map(|t| t.unread_count as usize)
        .sum();
    crate::shell::tab_strip_menu::unread_badge(other_unread, "direct.unread")
}

fn open_thread_conversation(s: &mut State, thread_id: &str, tx: &mut Tx) {
    let target = s
        .shell
        .direct
        .details
        .get(thread_id)
        .map(|t| t.target.clone())
        .or_else(|| {
            s.shell
                .direct
                .threads
                .iter()
                .find(|t| t.id == thread_id)
                .map(|t| t.target.clone())
        });
    let Some(target) = target.filter(|t| !t.directory.is_empty() && !t.session_id.is_empty())
    else {
        return;
    };
    close(s, tx);
    super::push_conversation::start(s, target.directory, target.session_id, None);
}

fn open_conversation_action(s: &State, thread_id: &str, scope: &std::rc::Rc<()>) -> Option<El> {
    let has_target = s
        .shell
        .direct
        .details
        .get(thread_id)
        .map(|t| &t.target)
        .or_else(|| {
            s.shell
                .direct
                .threads
                .iter()
                .find(|t| t.id == thread_id)
                .map(|t| &t.target)
        })
        .is_some_and(|target| !target.directory.is_empty() && !target.session_id.is_empty());
    if !has_target {
        return None;
    }
    let tid = thread_id.to_owned();
    Some(theme::open_conversation_button(
        t("direct.openConversation"),
        screen::action_tx(scope, move |s, tx| {
            open_thread_conversation(s, &tid, tx);
        }),
    ))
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
        .filter(|item| matches_query(item, &s.shell.direct.query.text))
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
        let key =
            if !s.shell.direct.query.text.trim().is_empty() && !s.shell.direct.threads.is_empty() {
                "direct.empty.search"
            } else if s.shell.direct.filter == theme::Filter::NeedsReply {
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
                    .map(|m| one_line(&m.readable_text()))
                    .unwrap_or_default();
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
                        preview: &preview,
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

/// A message's words on the inbox row's single line.
fn one_line(source: &str) -> String {
    let words = markdown::plain_text(source, true);
    words.split_whitespace().collect::<Vec<_>>().join(" ")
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
                .map(|msg| card::message(s, msg, agent_author, active_ask_id, sending, scope))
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
    let pending = &s.shell.direct.files;
    let send_disabled = sending
        || pending.is_reading(thread_id)
        || (draft_ref.text.trim().is_empty() && pending.field(thread_id).is_empty());
    let send_err = s
        .shell
        .direct
        .send_error
        .as_ref()
        .filter(|(tid, _)| tid == thread_id)
        .map(|(_, key)| t(key));
    let takes_files = files::supported(s);
    let footer = theme::reply_footer(
        prompt::input(draft_ref, takes_files, scope),
        t("direct.reply.placeholder"),
        draft_ref.focused,
        t("direct.reply.send"),
        send_disabled,
        pending.notice(thread_id).or(send_err),
        screen::action_tx(scope, submit_draft_reply),
        files::chips(s, thread_id, scope),
        takes_files.then(|| files::button(s, thread_id, scope)),
        talk::button(s, scope),
        s.shell.direct.talk.as_ref().and_then(|talk| talk.status()),
    );
    (header_info, body_items, footer)
}

fn render_inbox_overlay(s: &State, scope: &std::rc::Rc<()>, rtl: bool, output: &mut Vec<El>) {
    s.shell.direct.rendered_last_message.borrow_mut().take();
    let unread_chip =
        crate::shell::tab_strip_menu::exact_unread_badge(unread_count(s), "direct.unread");
    let toolbar = Some(build_inbox_toolbar(s, scope));
    let body_items = build_inbox_items(s, scope);
    let on_escape = (!s.shell.direct.query.text.is_empty()).then(|| {
        Box::new(screen::action_tx(scope, inbox_escape)) as Box<dyn Fn(&mut State, &mut Tx)>
    });

    output.push(theme::panel(
        theme::PanelChrome {
            title: t("direct.title"),
            agent_label: None,
            title_is_agent: false,
            unread_badge: unread_chip,
            back_control: None,
            back_unread_badge: None,
            trailing_action: None,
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
        cfg!(mobile) || s.shell.touch(),
        rtl,
        &s.shell.direct.floating,
        on_drag(scope),
        on_resize(scope),
        close,
        on_escape,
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
            back_unread_badge: other_unread_badge(s, thread_id),
            trailing_action: open_conversation_action(s, thread_id, scope),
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
        cfg!(mobile) || s.shell.touch(),
        rtl,
        &s.shell.direct.floating,
        on_drag(scope),
        on_resize(scope),
        close,
        Some(Box::new(screen::action_tx(scope, escape))),
    ));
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

/// The local time of day of a message or thread.
pub(super) fn format_hhmm(epoch_ms: u64) -> String {
    crate::shell::notifications::local_civil(epoch_ms as i64)
        .map_or_else(String::new, |(.., hour, minute)| {
            format!("{hour:02}:{minute:02}")
        })
}
