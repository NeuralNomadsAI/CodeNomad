use crate::{
    State,
    agent_api::FormOwner,
    strings::{locale, t},
};
use rune::{Cx, El, Key, KeyEvent, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue, form_controls,
    icon_button::{IconButton, IconButtonProfile},
    interruption,
    layout::{self, Layout},
    shell,
};
use std::rc::Rc;

pub(super) const PERMISSION_REJECT_REASON_MAX_LENGTH: usize = 4_096;

fn session_title(s: &State, session_id: &str) -> String {
    if let Some(l) = s.screen.launcher() {
        if let Some(title) = l
            .sessions
            .iter()
            .chain(&l.linked.rows)
            .find(|row| row.id == session_id)
            .map(|row| row.title.trim())
            .filter(|title| !title.is_empty())
        {
            return title.to_owned();
        }
        if let (Some(conn), Some(project)) = (&l.connection, &l.project)
            && let Some(title) = conn
                .session_child_title(project, session_id)
                .map(|title| title.trim().to_owned())
                .filter(|title| !title.is_empty())
        {
            return title;
        }
    }
    session_id.to_owned()
}

fn is_descendant_of(
    s: &State,
    active: &str,
    candidate: &str,
    parent_of: &impl Fn(&str) -> Option<String>,
) -> bool {
    if active.is_empty() || candidate.is_empty() || active == candidate {
        return false;
    }
    if s.agent
        .as_ref()
        .is_some_and(|a| a.descendant_sessions.contains(candidate))
    {
        return true;
    }
    let mut cursor = parent_of(candidate);
    let mut visited = std::collections::HashSet::from([candidate.to_owned()]);
    for _ in 0..16 {
        let Some(parent) = cursor else {
            break;
        };
        if parent == active {
            return true;
        }
        if !visited.insert(parent.clone()) {
            break;
        }
        cursor = parent_of(&parent);
    }
    false
}

fn is_known_session(s: &State, session_id: &str) -> bool {
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    if l.sessions
        .iter()
        .chain(&l.linked.rows)
        .any(|row| row.id == session_id)
    {
        return true;
    }
    if let (Some(conn), Some(project)) = (&l.connection, &l.project) {
        return conn.has_session_node(project, session_id);
    }
    false
}

fn open_external_label(render_locale: &str, s: &State, source_id: &str, project: bool) -> String {
    let title = if project {
        t("interruption.projectRequest").to_owned()
    } else {
        session_title(s, source_id)
    };
    catalogue::format(
        render_locale,
        "interruption.openExternal",
        &[("title", &title)],
    )
}

fn external_origin_label(s: &State, source_id: &str, project: bool) -> String {
    if project {
        t("interruption.projectRequest").to_owned()
    } else {
        format!(
            "{} · {}",
            t("interruption.otherConversation"),
            session_title(s, source_id)
        )
    }
}

pub(crate) fn any_agent_composing(s: &State) -> bool {
    s.draft.is_composing()
        || s.agent.as_ref().is_some_and(|a| {
            (a.picker && a.search.is_composing())
                || a.reasons.values().any(rune::edit::TextEdit::is_composing)
                || a.drafts
                    .values()
                    .any(|d| d.edit.is_composing() || d.custom.is_composing())
        })
}

fn in_text_field(s: &State, tx: &Tx) -> bool {
    let focused = tx.focused();
    if matches!(focused, Some("input" | "file-editor"))
        || focused.is_some_and(|key| {
            key.starts_with("field-") || key.starts_with("custom-") || key.starts_with("reason-")
        })
        || super::focused_field_key(s).is_some()
    {
        return true;
    }
    #[cfg(target_arch = "wasm32")]
    if focused
        .and_then(|key| key.strip_prefix("input-"))
        .is_some_and(|epoch| epoch.parse().ok() == Some(s.web_composer_input_epoch))
    {
        return true;
    }
    false
}

fn step_pending_request(s: &mut State, forward: bool) -> bool {
    let Some(a) = s.agent.as_mut() else {
        return false;
    };
    let ids = a.ids();
    if ids.len() <= 1 {
        return false;
    }
    let current = ids.iter().position(|id| *id == a.selected).unwrap_or(0);
    let next = if forward {
        (current + 1).min(ids.len() - 1)
    } else {
        current.saturating_sub(1)
    };
    if next != current {
        a.step_request(ids[next].clone());
    }
    true
}

fn handle_dock_preview_key(
    s: &mut State,
    scope: &std::rc::Rc<()>,
    rtl: bool,
    event: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    if !s.current_scope(scope)
        || s.screen.is_launcher()
        || crate::shell::shortcuts::modal_open(s)
        || crate::shell::shortcuts::overlay_open(s)
        || crate::shell::shortcuts::any_editor_composing(s)
    {
        return false;
    }
    if let Some(handled) =
        super::question_keys::handle_preview_key(s, event, in_text_field(s, tx), tx)
    {
        return handled;
    }
    if tx.key_repeat() {
        return false;
    }
    let Some(a) = s.agent.as_ref() else {
        return false;
    };
    if a.picker {
        return false;
    }
    let selected_permission = a.permissions.iter().find(|p| p.id == a.selected);
    let selected_form = a.forms.iter().find(|f| f.id == a.selected).map(|f| {
        (
            f.id.clone(),
            crate::agent_forms::answer(f, &a.drafts).is_ok(),
        )
    });
    if selected_permission.is_none() && selected_form.is_none() {
        return false;
    }

    let primary_mod = event.mods.ctrl || event.mods.cmd;
    if !a.dock_collapsed
        && primary_mod
        && !event.mods.alt
        && !event.mods.shift
        && !event.mods.logo
        && event.key == Key::Enter
    {
        if let Some(permission) = selected_permission {
            let id = permission.id.clone();
            let reason_focused = a.reasons.get(&id).is_some_and(|e| e.focused)
                || tx.focus_within(&format!("reason-{id}"));
            let decision = if reason_focused { "reject" } else { "once" };
            let sent = s
                .agent
                .as_mut()
                .is_some_and(|a| a.reply_permission(id, decision));
            if sent {
                tx.focus("pending-toggle", tx.focus_visible());
            }
            return sent;
        }
        if let Some((id, valid)) = selected_form {
            if !a.forms_locked() && valid {
                if let Some(a) = s.agent.as_mut() {
                    a.answer_form(&id);
                }
                tx.focus("pending-toggle", tx.focus_visible());
                return true;
            }
            return false;
        }
    }

    if event.mods.alt
        && !primary_mod
        && !event.mods.shift
        && !event.mods.logo
        && matches!(event.key, Key::Left | Key::Right)
    {
        let forward = if rtl {
            event.key == Key::Left
        } else {
            event.key == Key::Right
        };
        return step_pending_request(s, forward);
    }

    false
}

fn handle_dock_key(s: &mut State, scope: &std::rc::Rc<()>, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !s.current_scope(scope)
        || s.screen.is_launcher()
        || crate::shell::shortcuts::modal_open(s)
        || crate::shell::shortcuts::overlay_open(s)
        || crate::shell::shortcuts::any_editor_composing(s)
    {
        return false;
    }
    if super::question_keys::handle_key(s, event, in_text_field(s, tx), tx) {
        return true;
    }
    if tx.key_repeat() {
        return false;
    }
    let Some(a) = s.agent.as_ref() else {
        return false;
    };
    if a.picker {
        return false;
    }
    let selected_permission = a.permissions.iter().find(|p| p.id == a.selected);
    let selected_form = a
        .forms
        .iter()
        .find(|f| f.id == a.selected)
        .map(|f| f.id.clone());
    if selected_permission.is_none() && selected_form.is_none() {
        return false;
    }

    let primary_mod = event.mods.ctrl || event.mods.cmd;
    if in_text_field(s, tx) || primary_mod || event.mods.alt || event.mods.logo {
        return false;
    }

    if !event.mods.shift {
        match &event.key {
            Key::Text(ch) if ch == "[" => return step_pending_request(s, false),
            Key::Text(ch) if ch == "]" => return step_pending_request(s, true),
            _ => {}
        }
    }

    if a.dock_collapsed {
        return false;
    }

    if let Some(permission) = selected_permission {
        let decision = match &event.key {
            Key::Text(ch) if !event.mods.shift && (ch == "y" || ch == "a") => Some("once"),
            Key::Text(ch) if event.mods.shift && ch == "A" => Some("always"),
            Key::Text(ch) if !event.mods.shift && (ch == "n" || ch == "d") => Some("reject"),
            Key::Escape if !event.mods.shift => Some("reject"),
            _ => None,
        };
        if let Some(decision) = decision {
            let id = permission.id.clone();
            let sent = s
                .agent
                .as_mut()
                .is_some_and(|a| a.reply_permission(id, decision));
            if sent {
                tx.focus("pending-toggle", tx.focus_visible());
            }
            return sent;
        }
        return false;
    }

    if let Some(id) = selected_form
        && !a.forms_locked()
        && !event.mods.shift
        && event.key == Key::Escape
    {
        if let Some(a) = s.agent.as_mut() {
            a.cancel_form(id);
        }
        tx.focus("pending-toggle", tx.focus_visible());
        return true;
    }

    false
}

pub(crate) fn offline_status(a: &super::Ui) -> Option<El> {
    (!a.online && a.known).then(|| {
        form_controls::field_description(t("rune.reconnecting"))
            .role("status")
            .key("pending-offline-status")
    })
}
pub fn view(
    s: &State,
    cx: &Cx<State>,
    active: Option<&str>,
    parent_of: impl Fn(&str) -> Option<String>,
) -> El {
    let Some(a) = &s.agent else { return rune::el() };
    let ids = a.ids();
    let pending = !ids.is_empty();
    if !pending && !a.error {
        a.panel_mounted.set(false);
        a.clear_rendered_question();
        return rune::el();
    }
    let scope = s.input_scope.clone();
    let collapsed = pending && a.dock_collapsed;
    let mut body = interruption::panel(cx, false, pending, a.error, collapsed);
    let error_row = a.error.then(|| {
        rune_theme_codenomad::layout::action_row()
            .key("agent-error-row")
            .separate(Space::Sm)
            .child(form_controls::field_error(
                "agent-error",
                t("rune.control_error"),
            ))
            .child(
                layout::button(
                    t("rune.refresh_controls"),
                    a.busy,
                    crate::screen::action(&scope, |s: &mut State| {
                        if let Some(a) = s.agent.as_mut() {
                            a.refresh_controls()
                        }
                    }),
                )
                .key("controls-refresh"),
            )
    });
    if !pending {
        a.clear_rendered_question();
        if let Some(row) = error_row {
            body = body.child(row);
        }
    } else {
        let render_locale = locale();
        let active_session = active
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| a.session_id());
        let selected_permission = a.permissions.iter().find(|p| p.id == a.selected);
        let selected_form = if selected_permission.is_none() {
            a.forms.iter().find(|f| f.id == a.selected)
        } else {
            None
        };
        let (dock_kind, source_id, is_project) = if let Some(p) = selected_permission {
            (
                interruption::DockKind::Permission,
                p.target_session(active_session),
                false,
            )
        } else if let Some(f) = selected_form {
            let project = matches!(f.owner, FormOwner::Global(_));
            (
                interruption::DockKind::Question,
                f.owner.session_id(active_session),
                project,
            )
        } else {
            (interruption::DockKind::Question, active_session, false)
        };
        let is_own = !is_project && (source_id.is_empty() || source_id == active_session);
        let is_descendant =
            !is_own && !is_project && is_descendant_of(s, active_session, source_id, &parent_of);
        let is_other_conversation = !is_own && !is_project && !is_descendant;
        let is_external = is_project || is_other_conversation;
        let source_title = if is_own {
            s.chat_title.trim().to_owned()
        } else if is_project {
            String::new()
        } else {
            session_title(s, source_id)
        };
        let heading = if is_own {
            interruption::DockHeading::Own {
                title: t(if dock_kind == interruption::DockKind::Permission {
                    "interruption.permission"
                } else {
                    "interruption.question"
                }),
                session_title: (!source_title.is_empty()).then_some(source_title.as_str()),
            }
        } else if is_project {
            interruption::DockHeading::Project {
                title: t("interruption.projectRequest"),
            }
        } else {
            interruption::DockHeading::Origin {
                kind_label: t(if is_descendant {
                    "interruption.subagent"
                } else {
                    "interruption.otherConversation"
                }),
                source_title: source_title.as_str(),
            }
        };
        let toggle_tooltip = if collapsed {
            t("interruption.expand")
        } else {
            t("interruption.collapse")
        };
        let toggle_label_owned = (collapsed && !is_own)
            .then(|| open_external_label(render_locale, s, source_id, is_project));
        let toggle_label = toggle_label_owned.as_deref().unwrap_or(toggle_tooltip);
        let collapsed_pill = (collapsed && is_other_conversation).then(|| {
            let pill_label = t(if dock_kind == interruption::DockKind::Permission {
                "sessionList.status.needsPermission"
            } else {
                "sessionList.status.needsInput"
            });
            interruption::DockCollapsedPill {
                label: pill_label,
                on_open: Rc::new(crate::screen::action(&scope, |s: &mut State| {
                    if let Some(a) = s.agent.as_mut() {
                        a.dock_collapsed = false;
                        a.selected_explicit = true;
                    }
                })),
            }
        });
        let navigation = (ids.len() > 1).then(|| {
            let i = ids.iter().position(|id| *id == a.selected).unwrap_or(0);
            let prev = ids[i.saturating_sub(1)].clone();
            let next = ids[(i + 1).min(ids.len() - 1)].clone();
            rune_theme_codenomad::layout::action_row()
                .key("pending-navigation")
                .separate(Space::Sm)
                .child(
                    IconButton::action(&shell::icons::BACK, t("interruption.previous"))
                        .profile(IconButtonProfile::Toolbar)
                        .mirror_in_rtl(true)
                        .disabled(i == 0)
                        .on_press_tx(crate::screen::action_tx(
                            &scope,
                            move |s: &mut State, _tx| {
                                if let Some(a) = &mut s.agent {
                                    a.step_request(prev.clone());
                                }
                            },
                        ))
                        .key("pending-prev")
                        .build(),
                )
                .child(
                    form_controls::field_description(&format!("{} / {}", i + 1, ids.len()))
                        .role("status")
                        .key("pending-position"),
                )
                .child(
                    IconButton::action(&shell::icons::FORWARD, t("interruption.next"))
                        .profile(IconButtonProfile::Toolbar)
                        .mirror_in_rtl(true)
                        .disabled(i + 1 == ids.len())
                        .on_press_tx(crate::screen::action_tx(
                            &scope,
                            move |s: &mut State, _tx| {
                                if let Some(a) = &mut s.agent {
                                    a.step_request(next.clone());
                                }
                            },
                        ))
                        .key("pending-next")
                        .build(),
                )
        });
        let parent_label = (!collapsed && is_descendant).then(|| {
            let parent_id = parent_of(source_id);
            let parent = parent_id.as_deref().unwrap_or(active_session);
            let parent_title = if active == Some(parent) && !s.chat_title.trim().is_empty() {
                s.chat_title.trim().to_owned()
            } else {
                session_title(s, parent)
            };
            catalogue::format(
                render_locale,
                "interruption.parentConversation",
                &[("title", &parent_title)],
            )
        });
        let can_view = !is_own && !is_project && is_known_session(s, source_id);
        let origin_actions = (!collapsed && (is_descendant || can_view)).then(|| {
            let view_conversation = can_view.then(|| {
                let target_session = source_id.to_owned();
                let view_fn: Rc<dyn Fn(&mut State, &mut Tx)> = Rc::new(crate::screen::action_tx(
                    &scope,
                    move |s: &mut State, tx| {
                        crate::shell::choose_session(s, target_session.clone(), tx);
                    },
                ));
                (t("interruption.viewConversation"), view_fn)
            });
            interruption::DockOriginActions {
                parent_label: parent_label.as_deref(),
                view_conversation,
            }
        });
        let external_items: Vec<(String, String, bool)> = if !is_external {
            let mut items = Vec::new();
            for p in &a.permissions {
                let sid = p.target_session(active_session);
                let item_own = sid.is_empty() || sid == active_session;
                let item_desc = !item_own && is_descendant_of(s, active_session, sid, &parent_of);
                if !item_own && !item_desc {
                    items.push((p.id.clone(), sid.to_owned(), false));
                }
            }
            for f in &a.forms {
                match &f.owner {
                    FormOwner::Session => {}
                    FormOwner::Global(_) => {
                        items.push((f.id.clone(), "global".into(), true));
                    }
                    FormOwner::OtherSession(sid) => {
                        if !is_descendant_of(s, active_session, sid, &parent_of) {
                            items.push((f.id.clone(), sid.clone(), false));
                        }
                    }
                }
            }
            items
        } else {
            Vec::new()
        };
        let preview_copy = external_items.first().map(|(id, sid, project)| {
            (
                id.clone(),
                open_external_label(render_locale, s, sid, *project),
                external_origin_label(s, sid, *project),
                external_items.len(),
            )
        });
        let external_preview =
            preview_copy
                .as_ref()
                .map(|(preview_id, aria_label, origin_label, count)| {
                    let target_id = preview_id.clone();
                    interruption::DockExternalPreview {
                        aria_label: aria_label.as_str(),
                        origin_label: origin_label.as_str(),
                        count: *count,
                        on_open: Rc::new(crate::screen::action(&scope, move |s: &mut State| {
                            if let Some(a) = s.agent.as_mut() {
                                a.open_request(target_id.clone());
                            }
                        })),
                    }
                });
        body = body.child(interruption::dock_header(interruption::DockHeader {
            kind: dock_kind,
            heading,
            collapsed,
            toggle_label,
            toggle_tooltip,
            on_toggle: Rc::new(crate::screen::action(&scope, |s: &mut State| {
                if let Some(a) = s.agent.as_mut() {
                    a.dock_collapsed = !a.dock_collapsed;
                    a.selected_explicit = true;
                }
            })),
            collapsed_pill,
            navigation,
            origin_actions,
            external_preview,
        }));
        if collapsed {
            a.clear_rendered_question();
            if let Some(row) = error_row {
                body = body.child(interruption::dock_body().child(row));
            }
        } else {
            a.observe_rendered_question(selected_form);
            let (content, footer) = if let Some(p) = selected_permission {
                let header = if p.action.is_empty() {
                    form_controls::form_title(t("permissionApproval.kind.permission"))
                        .key("form-eyebrow")
                } else {
                    form_controls::form_header(
                        t("permissionApproval.kind.permission"),
                        &p.action,
                        false,
                    )
                };
                let mut panel = col().separate(Space::Sm).full_width().child(header);
                if let Some(status) = offline_status(a) {
                    panel = panel.child(status);
                }
                if !p.resources.is_empty() {
                    let mut resources = rune_theme_codenomad::card::Card::inset()
                        .key("permission-resources")
                        .separate(Space::Xs);
                    for resource in &p.resources {
                        resources = resources.child(
                            text(resource)
                                .text_role(TextRole::Mono)
                                .wrap_anywhere()
                                .selectable(true),
                        );
                    }
                    panel = panel.child(resources.build());
                }
                if !p.message.is_empty() {
                    panel = panel.child(
                        form_controls::field_description(&p.message)
                            .selectable(true)
                            .key("permission-message"),
                    );
                }
                if let Some(diff) = super::permission_diff::view(a, &scope, p) {
                    panel = panel.child(diff);
                }
                let id = p.id.clone();
                let reject_placeholder = t("permissionApproval.rejectReason.placeholder");
                panel = panel.child(form_controls::bounded_textarea(
                    &format!("reason-{}", p.id),
                    &a.reasons[&p.id],
                    reject_placeholder,
                    reject_placeholder,
                    !a.can_reject_permission(),
                    PERMISSION_REJECT_REASON_MAX_LENGTH,
                    crate::screen::edit(&scope, crate::screen::Editor::Reason(id)),
                ));
                let deny_id = p.id.clone();
                let once_id = p.id.clone();
                let mut buttons = vec![
                    layout::button_tx(
                        t("permissionApproval.actions.deny"),
                        !a.can_reply_permission(p, "reject"),
                        crate::screen::action_tx(&scope, move |s: &mut State, tx| {
                            if let Some(a) = s.agent.as_mut()
                                && a.reply_permission(deny_id.clone(), "reject")
                            {
                                tx.focus("pending-toggle", tx.focus_visible());
                            }
                        }),
                    )
                    .key("reject"),
                ];
                if p.can_save {
                    let always_id = p.id.clone();
                    buttons.push(
                        layout::button_tx(
                            t("permissionApproval.actions.alwaysAllow"),
                            !a.can_reply_permission(p, "always"),
                            crate::screen::action_tx(&scope, move |s: &mut State, tx| {
                                if let Some(a) = s.agent.as_mut()
                                    && a.reply_permission(always_id.clone(), "always")
                                {
                                    tx.focus("pending-toggle", tx.focus_visible());
                                }
                            }),
                        )
                        .key("allow_always"),
                    );
                }
                buttons.push(form_controls::primary_button_tx(
                    "allow_once",
                    t("permissionApproval.actions.allowOnce"),
                    !a.can_reply_permission(p, "once"),
                    crate::screen::action_tx(&scope, move |s: &mut State, tx| {
                        if let Some(a) = s.agent.as_mut()
                            && a.reply_permission(once_id.clone(), "once")
                        {
                            tx.focus("pending-toggle", tx.focus_visible());
                        }
                    }),
                ));
                let actions = form_controls::actions_row(buttons);
                (panel, actions)
            } else if let Some(f) = selected_form {
                crate::agent_form_view::form_panel(s, f)
            } else {
                (rune::el(), rune::el())
            };
            let mut inner = interruption::dock_body();
            if let Some(row) = error_row {
                inner = inner.child(row);
            }
            inner = inner
                .child(crate::scroll_hover::track_other_scroller_hover(
                    interruption::scroll_region()
                        .key(format!("pending-content-{}", a.selected))
                        .on_layout_tx(|s: &mut State, rect, tx| {
                            if let Some(a) = s.agent.as_ref() {
                                a.stamp_question_arrival(tx.clock());
                            }
                            if !s.screen.is_launcher()
                                && let Some(stack_scrolled) =
                                    s.tool_diff_preferences.record_pending_content_size(rect)
                            {
                                reveal_focused_control(s, stack_scrolled, tx);
                            } else {
                                tx.live_only();
                            }
                        })
                        .child(content.key("pending-fields").on_layout_tx(
                            |s: &mut State, rect, tx| {
                                if let Some(a) = s.agent.as_ref() {
                                    a.stamp_question_arrival(tx.clock());
                                }
                                if !s.screen.is_launcher()
                                    && let Some(stack_scrolled) =
                                        s.tool_diff_preferences.record_pending_fields_size(rect)
                                {
                                    reveal_focused_control(s, stack_scrolled, tx);
                                } else {
                                    tx.live_only();
                                }
                            },
                        ))
                        .hover_scrollbar(),
                    crate::scroll_hover::HOVER_PENDING_FIELDS,
                ))
                .child(footer.key("pending-actions"));
            body = body.child(inner);
        }
    }
    let preview_scope = scope.clone();
    let key_scope = scope.clone();
    let rtl = catalogue::direction(locale()) == "rtl";
    interruption::panel_host(
        body.on_key_preview(move |s: &mut State, event, tx| {
            handle_dock_preview_key(s, &preview_scope, rtl, event, tx)
        })
        .on_key(move |s: &mut State, event, tx| handle_dock_key(s, &key_scope, event, tx))
        .on_layout_tx(|s: &mut State, [_, _, w, h], tx| {
            let Some(a) = s.agent.as_ref() else {
                tx.live_only();
                return;
            };
            if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
                tx.live_only();
                return;
            }
            a.stamp_question_arrival(tx.clock());
            let was_mounted = a.panel_mounted.replace(true);
            if !was_mounted && !s.screen.is_launcher() && s.draft.focused {
                s.revision += 1;
                tx.instant();
                tx.scroll_into_view("composer");
                return;
            }
            tx.live_only();
        }),
    )
}

fn reveal_focused_control(s: &State, stack_scrolled: bool, tx: &mut Tx) {
    if let Some((field_key, inner_scroll)) =
        super::focused_control_key(s, s.tool_diff_preferences.focused_agent_control_key())
    {
        tx.instant();
        tx.scroll_into_view(field_key);
        if stack_scrolled && let Some(scroll_key) = inner_scroll {
            tx.scroll_into_view(scroll_key);
        }
        return;
    }
    tx.live_only();
}
