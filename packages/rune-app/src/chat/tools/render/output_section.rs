use super::super::format::{Formatted, format_unknown, path};
use super::super::{Tool, apply_patch, children, execute, shell};
use super::chrome::{push_section, rail_wrap_control, wrap_control};
use super::is_patch;
use crate::chat::{
    actions::Display,
    document::{self, HIGHLIGHT_LIMIT, TOOL_LIMIT, window},
    tool_diff, tool_patch,
};
use crate::{State, screen, strings::t};
use rune::{El, col, text};
use rune_theme_codenomad::{ansi, layout::Layout, timeline::search::Query, tool_card, transcript};
use serde_json::Value;
use std::sync::Arc;

pub(super) struct OutputContext<'a> {
    pub(super) message: &'a str,
    pub(super) key: &'a str,
    pub(super) tool: &'a Arc<Tool>,
    pub(super) parts: [&'a str; 4],
    pub(super) lang: &'a str,
    pub(super) pending: bool,
    pub(super) active: bool,
    pub(super) probe: bool,
    pub(super) skill: bool,
    pub(super) has_output: bool,
    pub(super) specialized_task: bool,
    pub(super) input_section_visible: bool,
    pub(super) shared_wrap: bool,
    pub(super) wrap: bool,
    pub(super) wrap_key: &'a str,
    pub(super) rich_diff: bool,
    pub(super) result_list: Option<El>,
    pub(super) structured: Option<&'a Value>,
    pub(super) owner_conversation: document::Conversation<'a>,
    pub(super) tool_expand_key: Option<children::ToolCopyKey>,
    pub(super) expanded_tool_output: Option<&'a str>,
    pub(super) query: Option<Query<'a>>,
}

pub(super) struct OutputSlots {
    pub(super) pre_diff: Option<El>,
    pub(super) diff_section: Option<El>,
}

pub(super) fn render_output_section(
    s: &State,
    block: &mut El,
    has_body_content: &mut bool,
    ctx: OutputContext<'_>,
) -> OutputSlots {
    let OutputContext {
        message,
        key,
        tool,
        parts,
        lang,
        pending,
        active,
        probe,
        skill,
        has_output,
        specialized_task,
        input_section_visible,
        shared_wrap,
        wrap,
        wrap_key,
        rich_diff,
        result_list,
        structured,
        owner_conversation,
        tool_expand_key,
        expanded_tool_output,
        query,
    } = ctx;
    let is_tool_truncated = tool_expand_key.is_some();
    let mut pre_diff: Option<El> = None;
    let mut diff_section: Option<El> = None;
    let handles_apply_patch = apply_patch::handles(tool);
    let apply_patch_body = (!pending && handles_apply_patch)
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
                block,
                has_body_content,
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
    if !output_expanded {
        return OutputSlots {
            pre_diff,
            diff_section,
        };
    }
    if let Some(patch) = apply_patch_body {
        push_section(block, has_body_content, tool_card::padded_block(patch));
    }
    if patch_native_fallback || !has_apply_patch_body {
        if !patch_native_fallback
            && !pending
            && is_patch(tool)
            && !rich_diff
            && !has_output
            && let Some(patch) = tool_patch::view(s, tool, key, query)
        {
            push_section(block, has_body_content, tool_card::padded_block(patch));
        }
        if skill {
            let output_key = format!("{key}-tool_output");
            let source = expanded_tool_output.unwrap_or(parts[0]);
            if probe {
                *has_body_content = true;
                if let Some(q) = query
                    && let Some(claimed) = q.claimed
                    && !claimed.get()
                    && document::skill_prose_matches(
                        s,
                        key,
                        &output_key,
                        source,
                        owner_conversation,
                        q,
                    )
                {
                    claimed.set(true);
                }
            } else {
                let clip_key = format!("{output_key}-pane");
                push_section(
                    block,
                    has_body_content,
                    tool_card::padded_block(crate::chat::reading::inner_scroller(
                        document::clipped_tool_pane(s, &clip_key, false, || {
                            document::prose_search(
                                s,
                                message,
                                key,
                                output_key,
                                source,
                                owner_conversation,
                                query,
                            )
                        }),
                        false,
                    )),
                );
            }
        } else if handles_apply_patch && has_output && !is_tool_truncated {
            let output_key = format!("{key}-tool_output");
            if probe {
                *has_body_content = true;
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
                    block,
                    has_body_content,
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
                structured.map(|value| format_unknown(value, Some(TOOL_LIMIT)))
            };
            if matches!(structured_out, Some(Formatted::TooLarge)) {
                push_section(
                    block,
                    has_body_content,
                    tool_card::padded_block(text(t("toolCall.output.tooLarge"))),
                );
            } else if !matches!(structured_out, Some(Formatted::Empty)) {
                let (formatted, formatted_lang) =
                    if let Some(Formatted::Text(text, lang)) = structured_out {
                        (Some(text), lang)
                    } else if tool.name == "execute"
                        && tool.status == "completed"
                        && expanded_tool_output.is_none()
                    {
                        match execute::formatted_output(parts[0]) {
                            Some(out) => (Some(out.text), out.language.unwrap_or("text")),
                            None => (None, "text"),
                        }
                    } else {
                        (None, "text")
                    };
                let (parts, lang) = if let Some(full) = expanded_tool_output {
                    (
                        [full, "", "", ""],
                        if is_patch(tool) { "diff" } else { lang },
                    )
                } else if let Some(formatted) = formatted.as_deref() {
                    ([formatted, "", "", ""], formatted_lang)
                } else {
                    (parts, lang)
                };
                let output_key = format!("{key}-tool_output");
                if has_output || expanded_tool_output.is_some() {
                    let shell = shell::matches(tool);
                    let highlight = tool.status != "running"
                        && (lang != "diff"
                            || parts
                                .iter()
                                .flat_map(|text| text.encode_utf16())
                                .nth(TOOL_LIMIT)
                                .is_none());
                    let fallback = || {
                        let content = window(
                            s,
                            output_key.clone(),
                            &parts,
                            document::search_limit_for(s, key, query),
                            |shown, units| {
                                if shell && !probe && tool.status == "running" {
                                    s.transcript_display.live_ansi(key, shown, wrap, query)
                                } else if shell
                                    && (ansi::present(shown)
                                        || shown
                                            .split('\r')
                                            .skip(1)
                                            .any(|tail| !tail.starts_with('\n')))
                                {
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
                        );
                        let pane = if shell {
                            tool_card::shell_output_pane(
                                content,
                                tool.status == "running" && !active,
                            )
                            .key(format!("{output_key}-scroll"))
                        } else {
                            tool_card::tool_pane(
                                content,
                                matches!(tool.name.as_str(), "edit" | "write" | "patch"),
                            )
                        };
                        let pane = crate::chat::reading::inner_scroller(pane, !wrap);
                        if rich_diff {
                            transcript::code_block_frame(
                                Some(lang),
                                vec![wrap_control(s, wrap_key, wrap)],
                                pane,
                            )
                        } else if !shared_wrap {
                            tool_card::code_section(
                                Some(lang),
                                vec![wrap_control(s, wrap_key, wrap)],
                                pane,
                            )
                        } else {
                            tool_card::output_shell(rail_wrap_control(s, wrap_key, wrap), pane)
                        }
                    };
                    if let Some(results) = result_list {
                        push_section(block, has_body_content, tool_card::padded_block(results));
                    } else if rich_diff {
                        if *has_body_content {
                            pre_diff = Some(std::mem::replace(block, col().full_width()));
                            *has_body_content = false;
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
                        // Keyed on the block's own child: opening the input above must not
                        // reset the output's scroll position.
                        let mut section = col().full_width().key(format!("{output_key}-section"));
                        push_section(&mut section, has_body_content, fallback());
                        *block = std::mem::replace(block, col()).child(section);
                    }
                }
            }
        }
        if !specialized_task && let Some(expand_key) = tool_expand_key {
            let copy_target = children::CopyKey::ToolSection(expand_key.clone());
            let mut footer = tool_card::CopyFooter::<State>::new()
                .maybe_feedback(super::super::clipboard::copy_feedback(s, &copy_target));
            if expanded_tool_output.is_none() {
                let failed = s
                    .transcript_display
                    .children
                    .expand_tool_failed(&expand_key);
                let reveal_key = format!("{key}-tool_output");
                footer = footer
                    .notice(t("toolCall.output.tooLarge"))
                    .expand_action(
                        format!("expand-{key}-output"),
                        t("messageBlock.hiddenText.showAll"),
                        false,
                        screen::action(&s.input_scope, move |s| {
                            children::Children::expand_tool_output(s, expand_key.clone());
                            Display::reveal_next(s, &reveal_key);
                        }),
                    )
                    .maybe_expand_error(failed.then(|| t("sessionList.loadError.retry")));
            }
            if let Some(el) = footer.build() {
                push_section(block, has_body_content, tool_card::padded_block(el));
            }
        }
    }
    OutputSlots {
        pre_diff,
        diff_section,
    }
}
