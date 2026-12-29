use super::super::{
    Tool, apply_patch, children,
    clipboard::{Section, copy},
    duration,
    format::error,
    task,
};
use crate::chat::{
    actions::Display,
    document::{self, window},
    message_actions,
};
use crate::{State, screen, strings::t};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, layout::Layout, markdown, timeline::search::Query, tool_card, transcript,
};

fn tool_header_focused(s: &State, key: &str) -> bool {
    let Some(focused) = s.transcript_display.focused_key() else {
        return false;
    };
    if let Some(rest) = focused.strip_prefix("toggle-") {
        return rest == key || rest.strip_prefix(key) == Some("-tool_input");
    }
    if let Some(rest) = focused
        .strip_prefix("goto-")
        .or_else(|| focused.strip_prefix("background-"))
        .or_else(|| focused.strip_prefix("header-input-"))
        .or_else(|| focused.strip_prefix("delete-"))
    {
        return rest == key;
    }
    if let Some(rest) = focused.strip_prefix("copy-") {
        return rest.strip_prefix(key) == Some("-output");
    }
    focused.strip_prefix(key) == Some("-wrap")
}

pub(in crate::chat) fn reveal_header_actions_global(s: &State, touch: bool) -> bool {
    touch
        || s.shell.touch()
        || cfg!(any(mobile, target_os = "ios"))
        || s.shell.has_floating()
        || crate::breakpoints::is_narrow_viewport(s.shell.width())
}

pub(super) fn reveal_header_actions(s: &State, key: &str, touch: bool) -> bool {
    reveal_header_actions_global(s, touch) || tool_header_focused(s, key)
}

pub(super) struct HeaderSpec<'a> {
    pub(super) message: &'a str,
    pub(super) tool: &'a Tool,
    pub(super) key: &'a str,
    pub(super) ancestors: &'a [&'a str],
    pub(super) tool_type: &'a str,
    pub(super) tool_detail: Option<&'a str>,
    pub(super) status: &'a str,
    pub(super) timing: Option<(u64, Option<u64>)>,
    pub(super) expanded: bool,
    pub(super) nested: bool,
    pub(super) user_shell: bool,
    pub(super) is_task: bool,
    pub(super) pending: bool,
    pub(super) probe: bool,
    pub(super) touch: bool,
    pub(super) has_output: bool,
    pub(super) report_truncated: bool,
    pub(super) is_tool_truncated: bool,
    pub(super) has_input: bool,
    pub(super) input_key: &'a str,
    pub(super) input_vis_key: &'a str,
    pub(super) default_input_visible: bool,
    pub(super) input_vis_toggled: bool,
    pub(super) input_section_visible: bool,
    pub(super) input_body_expanded: bool,
}

pub(super) fn build_header(s: &State, spec: HeaderSpec<'_>) -> El {
    let HeaderSpec {
        message,
        tool,
        key,
        ancestors,
        tool_type,
        tool_detail,
        status,
        timing,
        expanded,
        nested,
        user_shell,
        is_task,
        pending,
        probe,
        touch,
        has_output,
        report_truncated,
        is_tool_truncated,
        has_input,
        input_key,
        input_vis_key,
        default_input_visible,
        input_vis_toggled,
        input_section_visible,
        input_body_expanded,
    } = spec;
    let status_kind = match status {
        "toolCall.status.completed" => transcript::ToolStatus::Completed,
        "toolCall.status.running" => transcript::ToolStatus::Running,
        "toolCall.status.error" => transcript::ToolStatus::Error,
        "toolCall.status.pending" => transcript::ToolStatus::Pending,
        _ => transcript::ToolStatus::Unknown,
    };
    let (status_icon, status_label) = transcript::tool_status_parts(status_kind, t(status));
    let status_el = if probe {
        status_label
    } else {
        duration::view(s, key, timing, status_label, tool_card::timed_status)
    };
    let mut header_actions = Vec::new();
    if is_task
        && let Some(child_id) = task::watched_child(tool)
        && crate::chat::active_session(s) != Some(child_id)
    {
        let parent_ref = task::parent_child(message);
        let unavailable = !s
            .transcript_display
            .children
            .has_open_tab_fallback(s, child_id)
            && s.transcript_display
                .children
                .unavailable(parent_ref, child_id);
        let parent = parent_ref.map(str::to_owned);
        let target = child_id.to_owned();
        header_actions.push(
            transcript::goto_session_button(
                t("messageBlock.tool.goToSession.label"),
                unavailable || !crate::launcher::can_open_child_session(s),
                screen::action_tx(&s.input_scope, move |s, tx| {
                    children::Children::open_child(s, parent.as_deref(), &target, tx);
                }),
            )
            .key(format!("goto-{key}")),
        );
    }
    let backgroundable = !nested
        && !user_shell
        && tool.status == "running"
        && matches!(
            tool.name.to_ascii_lowercase().as_str(),
            "bash" | "shell" | "task" | "subagent"
        );
    if backgroundable {
        header_actions.push(
            transcript::background_button(
                t("promptInput.background.title"),
                screen::action(&s.input_scope, |s| {
                    children::Children::background_session(s);
                }),
            )
            .key(format!("background-{key}")),
        );
    }
    if has_output
        || report_truncated
        || is_tool_truncated
        || !pending && apply_patch::handles(tool) && apply_patch::has_patch(tool)
        || tool.name == "todowrite"
            && tool.metadata["todos"]
                .as_array()
                .is_some_and(|todos| !todos.is_empty())
    {
        header_actions.push(copy(s, message, key, &tool.id, Section::Output, ancestors));
    }
    if has_input {
        if !expanded {
            let open_card = key.to_owned();
            let open_input = input_key.to_owned();
            let open_vis = input_vis_key.to_owned();
            let flip_vis = if default_input_visible {
                input_vis_toggled
            } else {
                !input_vis_toggled
            };
            header_actions.push(
                transcript::arguments_button(
                    t("toolCall.header.showInputTitle"),
                    None,
                    screen::action(&s.input_scope, move |s| {
                        Display::set_expanded(s, &open_card, true);
                        if flip_vis {
                            Display::toggle(s, &open_vis);
                        }
                        Display::set_expanded(s, &open_input, true);
                    }),
                )
                .key(format!("header-input-{key}")),
            );
        } else if tool.name != "question"
            && !(pending
                && tool.name != "todowrite"
                && tool.input.as_str().is_none_or(str::is_empty))
        {
            let toggle_input = input_key.to_owned();
            let toggle_vis = input_vis_key.to_owned();
            let show = input_section_visible && input_body_expanded;
            let section_vis = input_section_visible;
            header_actions.push(
                transcript::arguments_button(
                    t(if show {
                        "toolCall.header.hideInputTitle"
                    } else {
                        "toolCall.header.showInputTitle"
                    }),
                    Some(show),
                    screen::action(&s.input_scope, move |s| {
                        if show {
                            Display::toggle(s, &toggle_vis);
                            Display::set_expanded(s, &toggle_input, false);
                        } else {
                            if !section_vis {
                                Display::toggle(s, &toggle_vis);
                            }
                            Display::set_expanded(s, &toggle_input, true);
                        }
                    }),
                )
                .key(format!("toggle-{input_key}")),
            );
        }
    }
    let mut deleting = false;
    if !nested
        && !user_shell
        && tool.part_index.is_some()
        && message_actions::has_backend(s)
        && s.messages
            .iter()
            .any(|row| row.id == message && row.completed)
    {
        let target = message_actions::tool_target(message, &tool.id);
        let delete_key = format!("delete-{key}");
        let focus_key = delete_key.clone();
        deleting = s.transcript_display.messages.pruning_target(&target);
        if message_actions::show_delete_parts(s) || deleting {
            header_actions.push(
                transcript::delete_button(
                    t(if deleting {
                        "messagePart.actions.deleting"
                    } else {
                        "messagePart.actions.delete"
                    }),
                    !message_actions::can_delete_parts(s),
                    deleting,
                    screen::action(&s.input_scope, move |s| {
                        message_actions::delete_parts_with_focus(
                            s,
                            Some(focus_key.clone()),
                            vec![target.clone()],
                        );
                    }),
                )
                .key(delete_key),
            );
        }
    }
    let reveal_actions = reveal_header_actions(s, key, touch) || deleting;
    let toggle = key.to_owned();
    tool_card::tool_header(
        format!("toggle-{key}"),
        format!("actions-{key}"),
        tool_type,
        tool_detail,
        expanded,
        status_icon,
        status_el,
        header_actions,
        reveal_actions,
        reveal_header_actions_global(s, touch),
        screen::action(&s.input_scope, move |s| {
            Display::set_expanded(s, &toggle, !expanded);
            if is_task && expanded {
                children::Children::release(s, &toggle);
                s.transcript_display.clear_step_anchors(&toggle);
            }
        }),
    )
}

pub(super) fn push_section(block: &mut El, has_body_content: &mut bool, el: El) {
    let section = if *has_body_content {
        tool_card::io_divider(el)
    } else {
        el
    };
    *has_body_content = true;
    *block = std::mem::replace(block, col()).child(section);
}

pub(super) fn wrap_control(s: &State, key: &str, wrap: bool) -> El {
    let key = key.to_owned();
    transcript::wrap_button(
        t(if wrap {
            "toolCall.diff.disableWordWrap"
        } else {
            "toolCall.diff.enableWordWrap"
        }),
        wrap,
        false,
        screen::action(&s.input_scope, {
            let key = key.clone();
            move |s| Display::toggle(s, &key)
        }),
    )
    .key(key)
}

pub(super) fn rail_wrap_control(s: &State, key: &str, wrap: bool) -> El {
    let key = key.to_owned();
    tool_card::rail_wrap_button(
        t(if wrap {
            "toolCall.diff.disableWordWrap"
        } else {
            "toolCall.diff.enableWordWrap"
        }),
        wrap,
        screen::action(&s.input_scope, {
            let key = key.clone();
            move |s| Display::toggle(s, &key)
        }),
    )
    .key(key)
}

pub(super) fn render_error(
    s: &State,
    message: &str,
    key: &str,
    tool: &Tool,
    ancestors: &[&str],
    query: Option<Query<'_>>,
) -> Option<El> {
    let error = error(tool);
    (tool.status == "error" && !error.is_empty()).then(|| {
        col()
            .full_width()
            .separate(Space::Sm)
            .child(transcript::io_section_label(
                t("toolCall.error.label"),
                true,
                Some(copy(s, message, key, &tool.id, Section::Error, ancestors)),
            ))
            .child(crate::chat::reading::inner_scroller(
                markdown::tool_pane(
                    window(
                        s,
                        format!("{key}-error"),
                        &[error],
                        document::search_limit_for(s, key, query),
                        |shown, _| {
                            rune_theme_codenomad::timeline::search::ink(text(shown), shown, query)
                                .full_width()
                                .wrap()
                                .content_direction()
                                .selectable(true)
                        },
                    ),
                    false,
                ),
                false,
            ))
    })
}
