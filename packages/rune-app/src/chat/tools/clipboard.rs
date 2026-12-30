use super::{
    Tool, apply_patch,
    children::{Children, CopyKey, ReportCopyKey, ToolCopyKey},
    error, output, task, todo,
};
use crate::{State, content::Part, screen, strings::t};
use rune::El;
use rune_theme_codenomad::markdown;

#[derive(Clone, Copy)]
pub(super) enum Section {
    Input,
    Output,
    Error,
}

pub(super) fn copy_feedback(
    s: &State,
    target: &CopyKey,
) -> Option<rune_theme_codenomad::tool_card::CopyFeedback<'static>> {
    use rune_theme_codenomad::tool_card::CopyFeedback;
    if s.transcript_display.children.copy_failed(target) {
        Some(CopyFeedback::Failed(t("messageSection.quote.copyFailed")))
    } else if s.transcript_display.children.copy_copied(target) {
        Some(CopyFeedback::Copied(t("markdown.codeBlock.copy.copied")))
    } else if s.transcript_display.children.copy_ready(target) {
        Some(CopyFeedback::Ready(t("toolCall.io.copyOutputAriaLabel")))
    } else {
        None
    }
}

pub(super) fn copy(
    s: &State,
    message: &str,
    card_key: &str,
    call: &str,
    section: Section,
    ancestors: &[&str],
) -> El {
    let (key, label, press) = copy_action(s, message, card_key, call, section, ancestors);
    markdown::copy_button(label, press).key(key)
}

pub(super) fn copy_action(
    s: &State,
    message: &str,
    card_key: &str,
    call: &str,
    section: Section,
    ancestors: &[&str],
) -> (
    String,
    &'static str,
    impl Fn(&mut State, &mut rune::Tx) + 'static,
) {
    let (message, call) = (message.to_owned(), call.to_owned());
    let ancestors_owned: Vec<String> = ancestors.iter().map(|&a| a.to_owned()).collect();
    let key = format!(
        "copy-{card_key}-{}",
        match section {
            Section::Input => "input",
            Section::Output => "output",
            Section::Error => "error",
        }
    );
    let copy_key = key.clone();
    (
        key,
        t(if matches!(section, Section::Input) {
            "toolCall.io.copyInputAriaLabel"
        } else {
            "toolCall.io.copyOutputAriaLabel"
        }),
        screen::action_tx(&s.input_scope, move |s, tx| {
            let anc_refs: Vec<&str> = ancestors_owned.iter().map(String::as_str).collect();
            let owner_parent = anc_refs.len().checked_sub(2).map(|i| anc_refs[i]);
            let child_truncated = message
                .strip_prefix("child:")
                .and_then(|v| v.split_once(':'))
                .and_then(|(child, row_id)| {
                    s.transcript_display
                        .children
                        .tool_truncated(owner_parent, child, row_id, &call)
                        .then(|| (child.to_owned(), row_id.to_owned()))
                });
            let async_copy = {
                let Some(tool) = lookup(s, &message, owner_parent, &call) else {
                    return;
                };
                let tool = tool.as_ref();
                let make_tool_key = |sec: u8| {
                    child_truncated.as_ref().map(|(child, row_id)| {
                        CopyKey::ToolSection(ToolCopyKey {
                            key: copy_key.clone(),
                            parent: owner_parent.map(str::to_owned),
                            child: child.clone(),
                            row_id: row_id.clone(),
                            call: call.clone(),
                            section: sec,
                        })
                    })
                };
                match section {
                    Section::Input => {
                        if let Some(async_key) = make_tool_key(0) {
                            Some(async_key)
                        } else {
                            if let Some(source) = super::format::bounded_json(
                                &tool.input,
                                super::children::MAX_COPY_BYTES,
                            ) {
                                tx.copy(source);
                            } else {
                                super::notify_sessions_error(
                                    s,
                                    t("messageSection.quote.copyFailed"),
                                );
                            }
                            None
                        }
                    }
                    Section::Output => {
                        if task::is_task(tool) {
                            let delivery = task::delivery(s, &message, tool, &anc_refs);
                            if let Some(d) = delivery.as_ref().filter(|d| d.report_truncated)
                                && let Some(parent) = task::parent_child(&message)
                                && let Some((row_id, part_idx)) = d.report_location
                            {
                                Some(CopyKey::Report(ReportCopyKey {
                                    key: copy_key.clone(),
                                    parent: parent.to_owned(),
                                    row_id: row_id.to_owned(),
                                    part_index: part_idx,
                                    child: task::child(tool).to_owned(),
                                }))
                            } else if let Some(async_key) =
                                (delivery.as_ref().and_then(|d| d.report).is_none())
                                    .then(|| make_tool_key(1))
                                    .flatten()
                            {
                                Some(async_key)
                            } else {
                                tx.copy(task::output(
                                    tool,
                                    delivery.as_ref().and_then(|d| d.report),
                                ));
                                None
                            }
                        } else if let Some(async_key) = make_tool_key(1) {
                            Some(async_key)
                        } else if let Some(value) = super::format::structured_output(tool) {
                            if let super::format::Formatted::Text(source, _) =
                                super::format::format_unknown(
                                    value,
                                    Some(super::children::MAX_COPY_BYTES),
                                )
                            {
                                tx.copy(source);
                            } else {
                                super::notify_sessions_error(
                                    s,
                                    t("messageSection.quote.copyFailed"),
                                );
                            }
                            None
                        } else if tool.name == "todowrite"
                            && let Some(source) = todo::copy(tool)
                        {
                            tx.copy(source);
                            None
                        } else if apply_patch::handles(tool)
                            && let Some(source) = apply_patch::copy_all(Some(s), tool)
                        {
                            tx.copy(source);
                            None
                        } else if super::shell::matches(tool)
                            && anc_refs.is_empty()
                            && !message.starts_with("child:")
                            && message != call
                        {
                            let card_key = super::tool_key(&message, &call);
                            let parts = super::shell::output_with_live(
                                tool,
                                s.transcript_display.live_shells.text(&card_key),
                            );
                            tx.copy(parts.concat());
                            None
                        } else {
                            let mut parts = [""; 4];
                            output(tool, &mut parts);
                            tx.copy(parts.concat());
                            None
                        }
                    }
                    Section::Error => {
                        if let Some(async_key) = make_tool_key(2) {
                            Some(async_key)
                        } else {
                            tx.copy(error(tool));
                            None
                        }
                    }
                }
            };
            if let Some(target) = async_copy {
                if !Children::commit_ready_copy(s, &target, tx) {
                    match target {
                        CopyKey::Report(report_key) => Children::copy_report(s, report_key, tx),
                        CopyKey::ToolSection(tool_key) => {
                            Children::copy_tool_section(s, tool_key, tx);
                        }
                        CopyKey::Steps { .. } | CopyKey::Prompt { .. } => {}
                    }
                }
            } else {
                s.transcript_display.children.cancel_copy();
            }
        }),
    )
}

fn lookup<'a>(
    s: &'a State,
    message: &str,
    owner_parent: Option<&str>,
    call: &str,
) -> Option<std::borrow::Cow<'a, Tool>> {
    if let Some((child, id)) = message
        .strip_prefix("child:")
        .and_then(|v| v.split_once(':'))
    {
        return s
            .transcript_display
            .children
            .steps(owner_parent, child)
            .iter()
            .find(|(row, tool)| row == id && tool.id == call)
            .map(|(_, tool)| std::borrow::Cow::Borrowed(tool.as_ref()));
    }
    let row = s.messages.iter().find(|m| m.id == message)?;
    if let Some(tool) = row.parts.iter().find_map(|part| match part {
        Part::Tool(tool) if tool.id == call => Some(std::borrow::Cow::Borrowed(tool.as_ref())),
        Part::Shell(shell) if row.id == call => Some(std::borrow::Cow::Owned(
            shell.as_tool(&row.id, super::shell::failure_notice(shell)),
        )),
        _ => None,
    }) {
        return Some(tool);
    }
    (row.role == "shell" && row.id == call)
        .then(|| super::shell::fallback_from_message(row))
        .flatten()
        .map(|shell| {
            std::borrow::Cow::Owned(shell.as_tool(&row.id, super::shell::failure_notice(&shell)))
        })
}
