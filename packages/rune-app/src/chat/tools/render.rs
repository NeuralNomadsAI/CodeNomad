use super::format::{error, header_parts, input_json, output, path, split_tool_title};
use super::{
    Tool, apply_patch,
    clipboard::{Section, copy},
    diagnostics, execute, question, search, shell, task, todo, tool_key,
};
use crate::chat::{
    actions::Display,
    document::{self, HIGHLIGHT_LIMIT, TOOL_LIMIT, window},
    media, message_actions, search_hit, tool_diff, tool_patch,
};
use crate::{
    State, screen,
    settings::{self, TranscriptRow},
    strings::{locale, t},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, ansi,
    layout::{self, Layout},
    markdown,
    timeline::search::Query,
    tool_card, transcript,
};
use std::sync::Arc;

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

pub(in crate::chat) fn view(s: &State, message: &str, tool: &Arc<Tool>, touch: bool) -> El {
    let key = tool_key(message, &tool.id);
    if matches!(
        tool.name.as_str(),
        "apply_patch" | "execute" | "question" | "skill"
    ) || task::is_task(tool)
        || !tool.pictures.is_empty()
    {
        return render(s, message, tool, &key, touch).key(key);
    }
    if tool.name == "edit" {
        let mut parts = [""; 4];
        output(tool, &mut parts);
        if tool_diff::candidate(tool, parts[0]) {
            // DiffView has live selection, modes and a virtual list of its own.
            return render(s, message, tool, &key, touch).key(key);
        }
    }
    let display = &s.transcript_display;
    let reveal_actions = reveal_header_actions(s, &key, touch);
    let patch_steps = is_patch(tool).then(|| {
        std::array::from_fn::<_, { tool_patch::FILE_LIMIT }, _>(|index| {
            display.steps(&format!("{key}-patch-{index}"))
        })
    });
    let live_tick = (tool.status == "running" && tool.started.is_some() && tool.ended.is_none())
        .then(|| (display.tool_clock.epoch(), display.tool_clock.generation()));
    let message_completed = s
        .messages
        .iter()
        .rev()
        .any(|row| row.id == message && row.completed);
    let deleting = tool.part_index.is_some()
        && message_actions::has_backend(s)
        && s.transcript_display
            .messages
            .pruning_target(&message_actions::tool_target(message, &tool.id));
    let stamp = (
        Arc::as_ptr(tool) as usize,
        std::rc::Rc::as_ptr(&s.input_scope) as usize,
        locale(),
        live_tick,
        [
            message_completed,
            reveal_actions,
            message_actions::has_backend(s),
            message_actions::can_delete_parts(s),
            deleting,
            display.search_revealed(&key),
        ],
        display
            .search_highlight
            .as_ref()
            .filter(|hit| hit.message == message),
        patch_steps,
        [
            settings::transcript_mode(s, TranscriptRow::tool(&tool.name)),
            settings::transcript_mode(s, TranscriptRow::Inputs),
            settings::transcript_mode(s, TranscriptRow::Diagnostics),
        ],
        [
            "",
            "-tool_input",
            "-tool_input_vis",
            "-tool_output",
            "-tool_output_section",
            "-wrap",
            "-error",
            "-diagnostics",
        ]
        .map(|suffix| {
            let section = format!("{key}{suffix}");
            (
                display.expanded(&section, false),
                display.expanded(&section, true),
                display.toggled(&section),
                display.steps(&section),
            )
        }),
    );
    markdown::hold_frame(key.clone(), stamp, || render(s, message, tool, &key, touch)).key(key)
}

fn is_patch(tool: &Tool) -> bool {
    matches!(tool.name.as_str(), "apply_patch" | "patch")
}

pub(super) fn reveal_header_actions_global(s: &State, touch: bool) -> bool {
    touch
        || s.shell.touch()
        || cfg!(any(target_os = "android", target_os = "ios"))
        || s.shell.has_floating()
        || (s.shell.width() > 0.0 && s.shell.width() < 768.0)
}

fn reveal_header_actions(s: &State, key: &str, touch: bool) -> bool {
    reveal_header_actions_global(s, touch) || tool_header_focused(s, key)
}

fn tool_query<'a>(s: &'a State, message: &str, tool: &Tool) -> Option<Query<'a>> {
    search_hit::query(
        s,
        message,
        codenomad_client::search::Kind::Tool,
        tool.part_index,
    )
}

pub(super) fn nested_card_expanded(s: &State, owner: &str, tool: &Tool, key: &str) -> bool {
    tool_query(s, owner, tool).is_some_and(|q| q.active)
        || s.transcript_display.expanded(key, false)
}

fn has_tool_input(tool: &Tool) -> bool {
    match &tool.input {
        serde_json::Value::Null => false,
        serde_json::Value::String(s) => !s.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
        serde_json::Value::Array(arr) => !arr.is_empty(),
        _ => true,
    }
}

pub(super) fn collapsed_header_unchanged(
    s: &State,
    message: &str,
    old: &Tool,
    next: &Tool,
) -> bool {
    if matches!(
        next.name.as_str(),
        "apply_patch" | "patch" | "execute" | "question" | "skill" | "todowrite"
    ) || task::is_task(next)
        || tool_query(s, message, next).is_some_and(|query| query.active)
        || s.transcript_display.expanded(
            &tool_key(message, &next.id),
            next.status == "error"
                || settings::transcript_mode(s, TranscriptRow::tool(&next.name)) == "expanded",
        )
        || !old.metadata["diagnostics"].is_null()
        || !next.metadata["diagnostics"].is_null()
    {
        return false;
    }
    fn copyable(tool: &Tool) -> bool {
        if matches!(tool.status.as_str(), "pending" | "streaming") {
            return false;
        }
        let mut parts = [""; 4];
        output(tool, &mut parts);
        super::format::structured_output(tool).is_some()
            || parts.iter().any(|part| !part.trim().is_empty())
    }
    header_parts(old) == header_parts(next)
        && has_tool_input(old) == has_tool_input(next)
        && copyable(old) == copyable(next)
}

pub(in crate::chat) fn match_hidden_by_inputs(
    s: &State,
    message: &str,
    tool: &Arc<Tool>,
    query: Query<'_>,
) -> bool {
    let key = tool_key(message, &tool.id);
    if settings::transcript_mode(s, TranscriptRow::Inputs) != "hidden"
        || !has_tool_input(tool)
        || s.transcript_display
            .expanded(&format!("{key}-tool_input"), false)
    {
        return false;
    }
    if !tool
        .input
        .as_str()
        .map(std::borrow::Cow::Borrowed)
        .or_else(|| {
            input_json(&tool.input, document::search_limit(Some(query)), true)
                .map(std::borrow::Cow::Owned)
        })
        .is_some_and(|input| query.matches(&input))
    {
        return false;
    }
    // Use the actual output renderer: shell commands, patches and errors can expose the same hit.
    let claimed = std::cell::Cell::new(false);
    let mut budget = super::children::STEP_LIMIT;
    let _ = render_body(
        s,
        message,
        tool,
        &key,
        &[],
        &mut budget,
        Some(Query {
            claimed: Some(&claimed),
            ..query
        }),
        true,
        false,
    );
    !claimed.get()
}

pub(super) fn render(s: &State, message: &str, tool: &Arc<Tool>, key: &str, touch: bool) -> El {
    let mut budget = super::children::STEP_LIMIT * 3;
    render_nested_with_touch(s, message, tool, key, &[], &mut budget, touch)
}

pub(super) fn render_nested(
    s: &State,
    message: &str,
    tool: &Arc<Tool>,
    key: &str,
    ancestors: &[&str],
    budget: &mut usize,
    touch: bool,
) -> El {
    render_nested_with_touch(s, message, tool, key, ancestors, budget, touch)
}

fn render_nested_with_touch(
    s: &State,
    message: &str,
    tool: &Arc<Tool>,
    key: &str,
    ancestors: &[&str],
    budget: &mut usize,
    touch: bool,
) -> El {
    let claimed = std::cell::Cell::new(false);
    let query = tool_query(s, message, tool).map(|query| Query {
        claimed: Some(&claimed),
        ..query
    });
    render_body(
        s, message, tool, key, ancestors, budget, query, false, touch,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_body(
    s: &State,
    message: &str,
    tool: &Arc<Tool>,
    key: &str,
    ancestors: &[&str],
    budget: &mut usize,
    query: Option<Query<'_>>,
    probe: bool,
    touch: bool,
) -> El {
    let active = query.is_some_and(|q| q.active);
    let nested = !ancestors.is_empty() || message.starts_with("child:");
    let expanded = active
        || s.transcript_display.expanded(
            key,
            !nested
                && (tool.status == "error"
                    || settings::transcript_mode(s, TranscriptRow::tool(&tool.name)) == "expanded"),
        );
    let is_task = task::is_task(tool);
    let can_watch_child = is_task
        && ancestors.len() < task::MAX_DEPTH
        && task::watched_child(tool).is_some_and(|cid| !ancestors.contains(&cid));
    let task_delivery = is_task
        .then(|| task::delivery(s, message, tool, ancestors))
        .flatten();
    let status = task_delivery
        .as_ref()
        .map(|d| d.status)
        .unwrap_or(match tool.status.as_str() {
            "completed" if tool.name == "execute" && tool.metadata["error"] == true => {
                "toolCall.status.error"
            }
            "completed" => "toolCall.status.completed",
            "error" => "toolCall.status.error",
            "running" => "toolCall.status.running",
            "pending" | "streaming" => "toolCall.status.pending",
            _ => "toolCall.status.unknown",
        });
    let (tool_type, tool_detail) = if tool.name == "execute" {
        split_tool_title(tool, execute::title(tool))
    } else if tool.name == "todowrite" {
        split_tool_title(tool, todo::title(tool))
    } else if tool.name == "question" {
        split_tool_title(tool, question::title(tool).into())
    } else if tool.name == "apply_patch" {
        split_tool_title(tool, apply_patch::title(tool))
    } else {
        header_parts(tool)
    };
    let toggle = key.to_owned();
    let mut parts = [""; 4];
    let pending = matches!(tool.status.as_str(), "pending" | "streaming");
    let lang = output(tool, &mut parts);
    if is_task {
        parts[0] = task::output(tool, task_delivery.as_ref().and_then(|d| d.report));
    } else if tool.name == "skill" && tool.status != "completed" {
        parts = [""; 4];
    }
    let report_truncated = task_delivery.as_ref().is_some_and(|d| d.report_truncated);
    let structured = super::format::structured_output(tool);
    let has_output =
        !pending && (structured.is_some() || parts.iter().any(|part| !part.trim().is_empty()));
    let skill = tool.name == "skill" && tool.status == "completed" && has_output;
    let result_list =
        (expanded && !active && tool.name == "websearch" && tool.status == "completed")
            .then(|| search::view(s, parts[0]))
            .flatten();
    let has_result_list = result_list.is_some();
    let rich_diff = expanded && !active && !nested && check_diff_candidate(tool, parts[0]);
    let wrap_key = format!("{key}-wrap");
    let wrap = !s.transcript_display.toggled(&wrap_key);
    let shared_wrap = expanded
        && has_output
        && !is_task
        && !skill
        && (tool.name != "apply_patch" || !apply_patch::has_patch(tool))
        && !is_patch(tool)
        && !has_result_list
        && !rich_diff
        && !matches!(tool.name.as_str(), "question" | "todowrite");
    // Per dev-docs/TRANSCRIPT.md, latestChildState drives both status and end time
    // across every launch/continuation card of the same background child.
    let timing = if let Some(delivery) = &task_delivery {
        if delivery.running {
            tool.started.map(|start| (start, None))
        } else {
            tool.started.zip(delivery.ended.map(Some))
        }
    } else {
        super::duration::tool_timing(tool)
    };
    let status_kind = match status {
        "toolCall.status.completed" => transcript::ToolStatus::Completed,
        "toolCall.status.running" => transcript::ToolStatus::Running,
        "toolCall.status.error" => transcript::ToolStatus::Error,
        "toolCall.status.pending" => transcript::ToolStatus::Pending,
        _ => transcript::ToolStatus::Unknown,
    };
    let status_badge = transcript::tool_status(status_kind, t(status));
    let status_el = if probe {
        status_badge
    } else {
        super::duration::view(s, key, timing, status_badge)
    };
    let input_key = format!("{key}-tool_input");
    let input_vis_key = format!("{key}-tool_input_vis");
    let has_input = has_tool_input(tool);
    let input_mode = settings::transcript_mode(s, TranscriptRow::Inputs);
    let default_input_visible = input_mode != "hidden";
    let input_vis_toggled = s.transcript_display.toggled(&input_vis_key);
    let mut input_data = None;
    let mut input_matched = false;
    let mut input_section_visible = false;
    let mut input_body_expanded = false;
    if expanded && has_input {
        let body_open = s
            .transcript_display
            .expanded(&input_key, input_mode == "expanded");
        let vis = if default_input_visible {
            !input_vis_toggled
        } else {
            input_vis_toggled || body_open
        };
        let allow_search_reveal = input_mode != "hidden";
        let resolved = ((vis && body_open) || (active && allow_search_reveal))
            .then(|| {
                if let Some(raw) = tool.input.as_str() {
                    return Some((std::borrow::Cow::Borrowed(raw), false));
                }
                if let Some(small) = input_json(&tool.input, TOOL_LIMIT, false) {
                    return Some((std::borrow::Cow::Owned(small), false));
                }
                if active && allow_search_reveal {
                    let expanded = input_json(&tool.input, document::search_limit(query), true)?;
                    if query.is_some_and(|q| q.matches(&expanded)) {
                        return Some((std::borrow::Cow::Owned(expanded), true));
                    }
                }
                None
            })
            .flatten();
        if let Some((text, matched)) = resolved {
            input_matched = matched
                || (active && allow_search_reveal && query.is_some_and(|q| q.matches(&text)));
            input_data = Some(text);
        }
        input_section_visible = vis || input_matched;
        input_body_expanded = (vis && body_open) || input_matched;
    }
    let mut header_actions = Vec::new();
    if is_task
        && let Some(child_id) = task::watched_child(tool)
        && crate::workspace::active_session(s) != Some(child_id)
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
                    super::children::Children::open_child(s, parent.as_deref(), &target, tx);
                }),
            )
            .key(format!("goto-{key}")),
        );
    }
    let owner_parent = ancestors.len().checked_sub(2).map(|i| ancestors[i]);
    let owner_conversation = if let Some(child_id) = ancestors.last().copied() {
        document::Conversation::Child {
            parent: owner_parent,
            id: child_id,
        }
    } else {
        document::Conversation::Root
    };
    let tool_expand_key = message
        .strip_prefix("child:")
        .and_then(|v| v.split_once(':'))
        .and_then(|(child, row_id)| {
            s.transcript_display
                .children
                .tool_truncated(owner_parent, child, row_id, &tool.id)
                .then(|| super::children::ToolCopyKey {
                    key: format!("copy-{key}-output"),
                    parent: owner_parent.map(str::to_owned),
                    child: child.to_owned(),
                    row_id: row_id.to_owned(),
                    call: tool.id.clone(),
                    section: 1,
                })
        });
    let expanded_tool_output = tool_expand_key
        .as_ref()
        .and_then(|k| s.transcript_display.children.loaded_tool_output(k));
    let is_tool_truncated = tool_expand_key.is_some();
    let backgroundable = !nested
        && tool.status == "running"
        && matches!(
            tool.name.to_ascii_lowercase().as_str(),
            "bash" | "shell" | "task" | "subagent"
        );
    let mut pinned_actions = Vec::new();
    if backgroundable {
        pinned_actions.push(
            transcript::background_button(
                t("promptInput.background.title"),
                screen::action(&s.input_scope, |s| {
                    super::children::Children::background_session(s);
                }),
            )
            .key(format!("background-{key}")),
        );
    }
    if has_output
        || report_truncated
        || is_tool_truncated
        || !pending
            && matches!(tool.name.as_str(), "apply_patch" | "patch")
            && apply_patch::has_patch(tool)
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
            let open_input = input_key.clone();
            let open_vis = input_vis_key.clone();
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
            && tool.name != "todowrite"
            && !(pending && tool.input.as_str().is_none_or(str::is_empty))
        {
            let toggle_input = input_key.clone();
            let toggle_vis = input_vis_key.clone();
            let show = input_section_visible && input_body_expanded;
            let section_vis = input_section_visible;
            header_actions.push(
                transcript::arguments_button(
                    t(if show {
                        "toolCall.header.hideInputTitle"
                    } else {
                        "toolCall.header.showInputTitle"
                    }),
                    None,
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
                .key(format!("toggle-{input_key}"))
                .expanded(show),
            );
        }
    }
    let mut deleting = false;
    if !nested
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
    let reveal_actions = reveal_header_actions(s, key, touch) || deleting;
    let header = tool_card::tool_header(
        format!("toggle-{key}"),
        format!("actions-{key}"),
        &tool_type,
        tool_detail.as_deref(),
        expanded,
        status_el,
        pinned_actions,
        header_actions,
        reveal_actions,
        screen::action(&s.input_scope, move |s| {
            Display::set_expanded(s, &toggle, !expanded);
            if is_task && expanded {
                super::children::Children::release(s, &toggle);
                s.transcript_display.clear_step_anchors(&toggle);
            }
        }),
    );
    let diagnostics = || diagnostics::view(s, key, tool);
    if !expanded {
        return tool_card::card(header, None, diagnostics());
    }
    let failure = render_error(s, message, key, tool, ancestors, query);
    if tool.name == "question"
        && let Some(questions) = question::view(s, key, tool)
    {
        let body = col()
            .full_width()
            .child(questions)
            .children((!tool.pictures.is_empty()).then(|| {
                tool_card::padded_block(col().separate(Space::Sm).children(media::tool(
                    s,
                    key,
                    &tool.pictures,
                )))
            }));
        return tool_card::card(header, Some(body), diagnostics());
    }
    if pending && tool.name != "todowrite" && tool.input.as_str().is_none_or(str::is_empty) {
        return tool_card::card(
            header,
            Some(tool_card::padded_block(text(t(
                "toolCall.pending.waitingToRun",
            )))),
            diagnostics(),
        );
    }
    if tool.name == "todowrite" {
        let pictures: Vec<_> = media::tool(s, key, &tool.pictures).collect();
        if failure.is_none() && pictures.is_empty() {
            return transcript::tool_card_framed(header, Some(todo::view(tool)), diagnostics());
        }
        let body = tool_card::padded_block(
            col()
                .full_width()
                .separate(Space::Sm)
                .children(failure)
                .child(todo::view(tool))
                .children(pictures),
        );
        return tool_card::card(header, Some(body), diagnostics());
    }
    let mut block = col().full_width();
    let mut has_body_content = false;
    let mut pre_diff: Option<El> = None;
    let mut diff_section: Option<El> = None;
    let task_body = (is_task && !probe)
        .then(|| {
            task::body(
                s,
                message,
                key,
                tool,
                parts[0],
                task_delivery.as_ref().and_then(|d| d.report_location),
                report_truncated,
                ancestors,
                budget,
                query,
                touch,
            )
        })
        .flatten();
    let specialized_task = is_task && (probe || task_body.is_some());
    // Specialized task prompts and execute scripts render inside the card body even when
    // generic tool inputs are hidden, matching Solid's tool-call.tsx.
    if probe && is_task {
        if let Some(q) = query
            && let Some(claimed) = q.claimed
            && !claimed.get()
        {
            let prompt = super::string(&tool.input, &["prompt"]);
            let output_conversation = (ancestors.len() < task::MAX_DEPTH)
                .then(|| task::watched_child(tool))
                .flatten()
                .filter(|id| !ancestors.contains(id))
                .map_or(document::Conversation::None, |id| {
                    document::Conversation::Child {
                        parent: task::parent_child(message),
                        id,
                    }
                });
            if (!prompt.is_empty()
                && document::bounded_prose_matches_for(
                    s,
                    key,
                    &format!("{key}-task-prompt"),
                    prompt,
                    task::PANE_LIMIT,
                    owner_conversation,
                    q,
                ))
                || (!parts[0].is_empty()
                    && document::bounded_prose_matches_for(
                        s,
                        key,
                        &format!("{key}-task-output"),
                        parts[0],
                        task::PANE_LIMIT,
                        output_conversation,
                        q,
                    ))
            {
                claimed.set(true);
            }
        }
    }
    let execute_details = (tool.name == "execute")
        .then(|| execute::view(s, key, tool, query))
        .flatten();
    if input_section_visible {
        let input_lang = if tool.input.is_string() {
            "text"
        } else {
            "json"
        };
        let toggle_body = input_key.clone();
        let next_expanded = !input_body_expanded;
        push_section(
            &mut block,
            &mut has_body_content,
            tool_card::io_section_header(
                format!("toggle-{key}-tool_input_section"),
                t("toolCall.io.input"),
                Some(input_lang),
                input_body_expanded,
                Some(copy(s, message, key, &tool.id, Section::Input, ancestors)),
                screen::action(&s.input_scope, move |s| {
                    Display::set_expanded(s, &toggle_body, next_expanded);
                }),
            ),
        );
        if input_body_expanded {
            if let Some(input) = input_data {
                let limit = if input_matched {
                    document::search_limit(query)
                } else {
                    TOOL_LIMIT
                };
                push_section(
                    &mut block,
                    &mut has_body_content,
                    crate::chat::reading::inner_scroller(
                        tool_card::tool_pane(
                            window(s, input_key, &[&input], limit, |shown, units| {
                                tool_card::search_code(
                                    shown,
                                    input_lang,
                                    units <= HIGHLIGHT_LIMIT,
                                    true,
                                    query,
                                )
                            }),
                            false,
                        ),
                        false,
                    ),
                );
            } else {
                push_section(
                    &mut block,
                    &mut has_body_content,
                    tool_card::padded_block(text(t("toolCall.output.tooLarge")).key(input_key)),
                );
            }
        }
    }
    if let Some(details) = task_body.or(execute_details) {
        push_section(
            &mut block,
            &mut has_body_content,
            tool_card::padded_block(details),
        );
    }
    let lang = if tool.name == "read" {
        markdown::language_for_path(path(tool))
    } else {
        lang
    };
    let apply_patch_body = (!pending && tool.name == "apply_patch")
        .then(|| apply_patch::view(s, message, key, tool, query))
        .flatten();
    let has_apply_patch_body = apply_patch_body.is_some();
    let patch_native_fallback = has_apply_patch_body
        && tool.status == "completed"
        && !apply_patch::has_patch(tool)
        && !parts[0].trim().is_empty();
    let has_collapsible_output =
        has_apply_patch_body || skill || ((has_output || is_tool_truncated) && !specialized_task);
    let output_section_key = format!("{key}-tool_output_section");
    let output_expanded =
        if !shared_wrap && input_section_visible && has_collapsible_output && !active {
            let expanded = s.transcript_display.expanded(&output_section_key, true);
            let toggle = output_section_key.clone();
            push_section(
                &mut block,
                &mut has_body_content,
                tool_card::io_section_header(
                    format!("toggle-{key}-tool_output"),
                    t("toolCall.io.output"),
                    None,
                    expanded,
                    None,
                    screen::action(&s.input_scope, move |s| {
                        Display::set_expanded(s, &toggle, !expanded);
                    }),
                ),
            );
            expanded
        } else {
            true
        };
    if output_expanded {
        if let Some(patch) = apply_patch_body {
            push_section(
                &mut block,
                &mut has_body_content,
                tool_card::padded_block(patch),
            );
        }
        if patch_native_fallback || !has_apply_patch_body {
            if !patch_native_fallback
                && !pending
                && is_patch(tool)
                && let Some(patch) = tool_patch::view(s, tool, key, query)
            {
                push_section(
                    &mut block,
                    &mut has_body_content,
                    tool_card::padded_block(patch),
                );
            }
            if skill {
                let output_key = format!("{key}-tool_output");
                if probe {
                    has_body_content = true;
                    if let Some(q) = query
                        && let Some(claimed) = q.claimed
                        && !claimed.get()
                        && document::skill_prose_matches(
                            s,
                            key,
                            &output_key,
                            parts[0],
                            owner_conversation,
                            q,
                        )
                    {
                        claimed.set(true);
                    }
                } else {
                    let clip_key = format!("{output_key}-pane");
                    push_section(
                        &mut block,
                        &mut has_body_content,
                        tool_card::padded_block(crate::chat::reading::inner_scroller(
                            document::clipped_tool_pane(s, &clip_key, false, || {
                                document::prose_search(
                                    s,
                                    message,
                                    key,
                                    output_key,
                                    parts[0],
                                    owner_conversation,
                                    query,
                                )
                            }),
                            false,
                        )),
                    );
                }
            } else if tool.name == "apply_patch" && has_output && !is_tool_truncated {
                let output_key = format!("{key}-tool_output");
                if probe {
                    has_body_content = true;
                    if let Some(q) = query
                        && let Some(claimed) = q.claimed
                        && !claimed.get()
                        && document::bounded_prose_matches_for(
                            s,
                            key,
                            &output_key,
                            parts[0],
                            TOOL_LIMIT,
                            owner_conversation,
                            q,
                        )
                    {
                        claimed.set(true);
                    }
                } else {
                    let clip_key = format!("{output_key}-pane");
                    push_section(
                        &mut block,
                        &mut has_body_content,
                        tool_card::padded_block(crate::chat::reading::inner_scroller(
                            document::clipped_tool_pane(s, &clip_key, false, || {
                                document::prose_pane_search(
                                    s,
                                    message,
                                    key,
                                    output_key,
                                    parts[0],
                                    tool.status == "running",
                                    TOOL_LIMIT,
                                    owner_conversation,
                                    query,
                                )
                            }),
                            false,
                        )),
                    );
                }
            } else if (has_output || is_tool_truncated) && !specialized_task {
                let structured_out = if expanded_tool_output.is_some() {
                    None
                } else {
                    structured.map(|value| super::format::format_unknown(value, Some(TOOL_LIMIT)))
                };
                if matches!(structured_out, Some(super::format::Formatted::TooLarge)) {
                    push_section(
                        &mut block,
                        &mut has_body_content,
                        tool_card::padded_block(text(t("toolCall.output.tooLarge"))),
                    );
                } else if !matches!(structured_out, Some(super::format::Formatted::Empty)) {
                    let (formatted, formatted_lang) =
                        if let Some(super::format::Formatted::Text(text, lang)) = structured_out {
                            (Some(text), lang)
                        } else {
                            (
                                (tool.name == "execute"
                                    && tool.status == "completed"
                                    && expanded_tool_output.is_none())
                                .then(|| execute::formatted_output(parts[0]))
                                .flatten(),
                                "json",
                            )
                        };
                    let (parts, lang) = if let Some(full) = expanded_tool_output {
                        (
                            [full, "", "", ""],
                            if tool.name == "apply_patch" {
                                "diff"
                            } else {
                                lang
                            },
                        )
                    } else if let Some(formatted) = formatted.as_deref() {
                        ([formatted, "", "", ""], formatted_lang)
                    } else {
                        (parts, lang)
                    };
                    let output_key = format!("{key}-tool_output");
                    if has_output || expanded_tool_output.is_some() {
                        let terminal =
                            shell::matches(tool) && parts.iter().any(|text| ansi::present(text));
                        let highlight = tool.status != "running"
                            && (lang != "diff"
                                || parts
                                    .iter()
                                    .flat_map(|text| text.encode_utf16())
                                    .nth(TOOL_LIMIT)
                                    .is_none());
                        let fallback = || {
                            let pane = crate::chat::reading::inner_scroller(
                                tool_card::tool_pane(
                                    window(
                                        s,
                                        output_key.clone(),
                                        &parts,
                                        document::search_limit_for(s, key, query),
                                        |shown, units| {
                                            if !probe
                                                && tool.status == "running"
                                                && shell::matches(tool)
                                            {
                                                s.transcript_display
                                                    .live_ansi(key, shown, wrap, query)
                                            } else if terminal {
                                                ansi::search_code(shown, wrap, query)
                                            } else {
                                                tool_card::search_code(
                                                    shown,
                                                    lang,
                                                    highlight && units <= HIGHLIGHT_LIMIT,
                                                    wrap,
                                                    query,
                                                )
                                            }
                                        },
                                    ),
                                    matches!(tool.name.as_str(), "edit" | "write"),
                                ),
                                !wrap,
                            );
                            if rich_diff {
                                transcript::code_block_frame(
                                    Some(lang),
                                    vec![wrap_control(s, &wrap_key, wrap)],
                                    pane,
                                )
                            } else if !shared_wrap {
                                tool_card::code_section(
                                    Some(lang),
                                    vec![wrap_control(s, &wrap_key, wrap)],
                                    pane,
                                )
                            } else {
                                tool_card::output_shell(rail_wrap_control(s, &wrap_key, wrap), pane)
                            }
                        };
                        if let Some(results) = result_list {
                            push_section(
                                &mut block,
                                &mut has_body_content,
                                tool_card::padded_block(results),
                            );
                        } else if rich_diff {
                            if has_body_content {
                                pre_diff = Some(std::mem::replace(&mut block, col().full_width()));
                                has_body_content = false;
                            }
                            diff_section = Some(tool_diff::body(
                                s,
                                message,
                                key,
                                tool,
                                parts[0],
                                path(tool),
                                fallback,
                            ));
                        } else {
                            push_section(&mut block, &mut has_body_content, fallback());
                        }
                    }
                    if let Some(expand_key) = tool_expand_key {
                        let copy_target = super::children::CopyKey::ToolSection(expand_key.clone());
                        let mut footer = col().full_width().separate(Space::Xs);
                        let mut has_footer = false;
                        if expanded_tool_output.is_none() {
                            has_footer = true;
                            let failed = s
                                .transcript_display
                                .children
                                .expand_tool_failed(&expand_key);
                            let reveal_key = output_key;
                            footer = footer.child(
                                layout::action_row()
                                    .child(text(t("toolCall.output.tooLarge")).role("status"))
                                    .child(
                                        layout::button(
                                            t("messageBlock.hiddenText.showAll"),
                                            false,
                                            screen::action(&s.input_scope, move |s| {
                                                super::children::Children::expand_tool_output(
                                                    s,
                                                    expand_key.clone(),
                                                );
                                                Display::reveal_next(s, &reveal_key);
                                            }),
                                        )
                                        .key(format!("expand-{key}-output")),
                                    ),
                            );
                            if failed {
                                footer = footer
                                    .child(text(t("sessionList.loadError.retry")).role("status"));
                            }
                        }
                        if s.transcript_display.children.copy_failed(&copy_target) {
                            has_footer = true;
                            footer = footer
                                .child(text(t("messageSection.quote.copyFailed")).role("status"));
                        } else if s.transcript_display.children.copy_copied(&copy_target) {
                            has_footer = true;
                            footer = footer
                                .child(text(t("markdown.codeBlock.copy.copied")).role("status"));
                        } else if s.transcript_display.children.copy_ready(&copy_target) {
                            has_footer = true;
                            footer = footer
                                .child(text(t("toolCall.io.copyOutputAriaLabel")).role("status"));
                        }
                        if has_footer {
                            push_section(
                                &mut block,
                                &mut has_body_content,
                                tool_card::padded_block(footer),
                            );
                        }
                    }
                }
            }
        }
    }
    if let Some(err) = failure {
        push_section(
            &mut block,
            &mut has_body_content,
            tool_card::padded_block(err),
        );
    }
    if tool.name == "execute"
        && let Some(notice) = execute::notice(tool)
    {
        push_section(
            &mut block,
            &mut has_body_content,
            tool_card::padded_block(notice),
        );
    }
    let pictures: Vec<_> = media::tool(s, key, &tool.pictures).collect();
    if !pictures.is_empty() {
        push_section(
            &mut block,
            &mut has_body_content,
            tool_card::padded_block(col().full_width().separate(Space::Sm).children(pictures)),
        );
    }
    let card = if let Some(diff_el) = diff_section {
        let mut framed = col().full_width();
        if let Some(pre) = pre_diff {
            framed = framed.child(tool_card::io_section_box(pre, true, false));
        }
        framed = framed.child(diff_el);
        if has_body_content {
            framed = framed.child(tool_card::io_section_box(block, false, true));
        }
        transcript::tool_card_framed(header, Some(framed), diagnostics())
    } else {
        tool_card::card(header, has_body_content.then_some(block), diagnostics())
    };
    if !probe && can_watch_child {
        task::observe(s, key, task::parent_child(message), tool, card)
    } else {
        card
    }
}

fn push_section(block: &mut El, has_body_content: &mut bool, el: El) {
    let section = if *has_body_content {
        tool_card::io_divider(el)
    } else {
        el
    };
    *has_body_content = true;
    *block = std::mem::replace(block, col()).child(section);
}

fn wrap_control(s: &State, key: &str, wrap: bool) -> El {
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

fn rail_wrap_control(s: &State, key: &str, wrap: bool) -> El {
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

fn render_error(
    s: &State,
    message: &str,
    key: &str,
    tool: &Tool,
    ancestors: &[&str],
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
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

#[cfg(test)]
static TEST_DIFF_CANDIDATE_ACTIVE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static TEST_DIFF_CANDIDATE_COUNTERS: std::sync::Mutex<Vec<(std::thread::ThreadId, usize)>> =
    std::sync::Mutex::new(Vec::new());

fn check_diff_candidate(tool: &Tool, output: &str) -> bool {
    #[cfg(test)]
    if TEST_DIFF_CANDIDATE_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) > 0 {
        let me = std::thread::current().id();
        let mut slots = TEST_DIFF_CANDIDATE_COUNTERS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = slots.iter_mut().find(|slot| slot.0 == me) {
            slot.1 += 1;
        }
    }
    tool_diff::candidate(tool, output)
}

#[cfg(test)]
fn with_diff_candidate_count<T>(f: impl FnOnce() -> T) -> (T, usize) {
    use std::sync::atomic::Ordering;
    let me = std::thread::current().id();
    {
        let mut slots = TEST_DIFF_CANDIDATE_COUNTERS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slots.retain(|slot| slot.0 != me);
        slots.push((me, 0));
    }
    TEST_DIFF_CANDIDATE_ACTIVE.fetch_add(1, Ordering::Relaxed);
    struct Reset(std::thread::ThreadId);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_DIFF_CANDIDATE_ACTIVE.fetch_sub(1, Ordering::Relaxed);
            let mut slots = TEST_DIFF_CANDIDATE_COUNTERS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            slots.retain(|slot| slot.0 != self.0);
        }
    }
    let guard = Reset(me);
    let out = f();
    let count = {
        let slots = TEST_DIFF_CANDIDATE_COUNTERS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slots
            .iter()
            .find(|slot| slot.0 == me)
            .map_or(0, |slot| slot.1)
    };
    drop(guard);
    (out, count)
}

#[cfg(test)]
#[test]
fn collapsed_edit_card_skips_diff_candidate_scan() {
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        serde_json::json!({
            "toolCallExpansionDefaults": {
                "tools": { "edit": "collapsed" }
            }
        }),
    );
    let patch = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@\n fn f() {\n-    let old = 1;\n+    let next = 2;\n }\n";
    let msg: crate::history::Row = crate::history::decode_message(&serde_json::json!({
        "id": "m-diff",
        "type": "assistant",
        "time": {"created": 1, "completed": 2},
        "content": [{
            "type": "tool",
            "id": "edit-1",
            "name": "edit",
            "state": {
                "status": "completed",
                "input": {"filePath": "src/lib.rs"},
                "content": [{"type": "text", "text": "ok"}],
                "metadata": {"diff": patch}
            }
        }]
    }))
    .expect("edit message")
    .into();
    let tool = match &msg.parts[0] {
        crate::content::Part::Tool(tool) => tool,
        _ => panic!("expected tool part"),
    };
    let (_, collapsed_scans) = with_diff_candidate_count(|| {
        crate::strings::with_locale("en", || view(&s, &msg.id, tool, false))
    });
    assert_eq!(
        collapsed_scans, 0,
        "collapsed edit card must not run diff candidate scanning"
    );

    let key = tool_key(&msg.id, &tool.id);
    Display::set_expanded(&mut s, &key, true);
    let (_, expanded_scans) = with_diff_candidate_count(|| {
        crate::strings::with_locale("en", || view(&s, &msg.id, tool, false))
    });
    assert!(
        expanded_scans >= 1,
        "expanded edit card must evaluate diff candidate scanning"
    );
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tr20_tr24_tests;
