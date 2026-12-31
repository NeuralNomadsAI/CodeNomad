use super::super::format::{header_parts, input_json, output, path, split_tool_title};
use super::super::{
    Tool, apply_patch, children,
    clipboard::{Section, copy},
    diagnostics, duration, execute, question, search, shell, string, task, todo,
};
use super::chrome::{self, HeaderSpec, push_section, render_error};
use super::output_section::{self, OutputContext};
use super::{check_diff_candidate, has_tool_input, is_patch, tool_query};
use crate::chat::{
    actions::Display,
    document::{self, HIGHLIGHT_LIMIT, TOOL_LIMIT, window},
    media,
};
use crate::{
    State, screen,
    settings::{self, TranscriptRow},
    strings::t,
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, layout::Layout, markdown, timeline::search::Query, tool_card, transcript,
};
use std::sync::Arc;

pub(super) fn render_nested_with_touch(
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
        s, message, tool, key, ancestors, budget, query, false, false, touch,
    )
}

pub(super) fn render_user_shell(
    s: &State,
    message: &str,
    tool: &Arc<Tool>,
    key: &str,
    budget: &mut usize,
    touch: bool,
) -> El {
    let claimed = std::cell::Cell::new(false);
    let query = crate::chat::search_hit::shell_query(s, message).map(|query| Query {
        claimed: Some(&claimed),
        ..query
    });
    render_body(
        s,
        message,
        tool,
        key,
        &[],
        budget,
        query,
        false,
        true,
        touch,
    )
}

pub(super) fn title(tool: &Tool) -> (String, Option<String>) {
    if tool.name == "execute" {
        split_tool_title(tool, execute::title(tool))
    } else if tool.name == "todowrite" {
        split_tool_title(tool, todo::title(tool))
    } else if tool.name == "question" {
        split_tool_title(tool, question::title(tool).into())
    } else if apply_patch::handles(tool) {
        split_tool_title(tool, apply_patch::title(tool))
    } else {
        header_parts(tool)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_body(
    s: &State,
    message: &str,
    tool: &Arc<Tool>,
    key: &str,
    ancestors: &[&str],
    budget: &mut usize,
    query: Option<Query<'_>>,
    probe: bool,
    user_shell: bool,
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
    let (tool_type, tool_detail) = title(tool);
    let mut parts = [""; 4];
    let pending = matches!(tool.status.as_str(), "pending" | "streaming");
    // Root session cards only: child-session cards can run in another directory, and
    // composer `!` shells are unchanged.
    let root_agent_shell = !nested && !user_shell && shell::matches(tool);
    let live_shell_text = (root_agent_shell && !pending)
        .then(|| {
            s.transcript_display.live_shells.tail(
                key,
                tool,
                document::search_limit_for(s, key, query),
            )
        })
        .flatten();
    let lang = if root_agent_shell {
        parts = shell::output_with_live(tool, live_shell_text);
        "bash"
    } else {
        output(tool, &mut parts)
    };
    if is_task {
        parts[0] = task::output(tool, task_delivery.as_ref().and_then(|d| d.report));
    } else if tool.name == "skill" && tool.status != "completed" {
        parts = [""; 4];
    }
    let report_truncated = task_delivery.as_ref().is_some_and(|d| d.report_truncated);
    let structured = super::super::format::structured_output(tool);
    let has_output =
        !pending && (structured.is_some() || parts.iter().any(|part| !part.trim().is_empty()));
    let skill = tool.name == "skill" && tool.status == "completed";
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
        && (!apply_patch::handles(tool) || !apply_patch::has_patch(tool))
        && !is_patch(tool)
        && !has_result_list
        && !rich_diff
        && !matches!(tool.name.as_str(), "question" | "todowrite");
    // The newest round of a background child drives both status and end time across
    // every launch/continuation card of that child, until it reports terminally.
    let timing = if let Some(delivery) = &task_delivery {
        if delivery.running {
            tool.started.map(|start| (start, None))
        } else {
            tool.started.zip(delivery.ended.map(Some))
        }
    } else {
        duration::tool_timing(tool)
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
                .then(|| children::ToolCopyKey {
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
    let header = chrome::build_header(
        s,
        HeaderSpec {
            message,
            tool,
            key,
            ancestors,
            tool_type: &tool_type,
            tool_detail: tool_detail.as_deref(),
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
            input_key: &input_key,
            input_vis_key: &input_vis_key,
            default_input_visible,
            input_vis_toggled,
            input_section_visible,
            input_body_expanded,
        },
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
    let mut block = col().full_width();
    let mut has_body_content = false;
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
            let prompt = string(&tool.input, &["prompt"]);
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
        .then(|| execute::view(s, message, key, tool, query))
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
    if tool.name == "todowrite" {
        let pictures: Vec<_> = media::tool(s, key, &tool.pictures).collect();
        if failure.is_none() && pictures.is_empty() {
            let plan = todo::view(tool);
            let body = if has_body_content {
                col()
                    .full_width()
                    .child(tool_card::io_section_box(block, true, false))
                    .child(plan)
            } else {
                plan
            };
            return transcript::tool_card_framed(header, Some(body), diagnostics());
        }
        let body = tool_card::padded_block(
            col()
                .full_width()
                .separate(Space::Sm)
                .children(failure)
                .child(todo::view(tool))
                .children(pictures),
        );
        push_section(&mut block, &mut has_body_content, body);
        return tool_card::card(header, Some(block), diagnostics());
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
    let slots = output_section::render_output_section(
        s,
        &mut block,
        &mut has_body_content,
        OutputContext {
            message,
            key,
            tool,
            parts,
            lang,
            pending,
            active,
            probe,
            skill: skill && (has_output || expanded_tool_output.is_some()),
            has_output,
            specialized_task,
            input_section_visible,
            shared_wrap,
            wrap,
            wrap_key: &wrap_key,
            rich_diff,
            result_list,
            structured,
            owner_conversation,
            tool_expand_key,
            expanded_tool_output,
            query,
        },
    );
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
    let card = if let Some(diff_el) = slots.diff_section {
        let mut framed = col().full_width();
        if let Some(pre) = slots.pre_diff {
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
