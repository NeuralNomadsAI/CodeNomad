use super::{Intent, PartIdentity, PartTarget, ReturnFocus, available, start};
use crate::{Phase, State};
use codenomad_client::message_actions::PrunePartTarget;

pub(in crate::chat) fn has_backend(s: &State) -> bool {
    s.transcript_display.messages.backend.is_some()
}

pub(in crate::chat) fn can_delete_parts(s: &State) -> bool {
    has_backend(s) && available(s)
}

pub(in crate::chat) fn show_delete_parts(s: &State) -> bool {
    has_backend(s) && s.phase == Phase::Ready
}

pub(in crate::chat) fn tool_target(message_id: &str, tool_id: &str) -> PartTarget {
    PartTarget {
        message_id: message_id.to_owned(),
        identity: PartIdentity::Tool {
            id: tool_id.to_owned(),
        },
    }
}

pub(in crate::chat) fn reasoning_target(
    message_id: &str,
    part: &crate::content::Reasoning,
) -> PartTarget {
    PartTarget {
        message_id: message_id.to_owned(),
        identity: PartIdentity::Reasoning {
            text: part.text.clone(),
            truncated_units: (part.retained_units < part.units).then_some(part.units),
            created: part.created,
            completed: part.completed,
        },
    }
}

fn local_identity_unique(s: &State, target: &PartTarget) -> bool {
    let Some(row) = s.messages.iter().find(|row| row.id == target.message_id) else {
        return false;
    };
    if !row.completed {
        return false;
    }
    let matches = row
        .parts
        .iter()
        .filter(|part| match (&target.identity, part) {
            (PartIdentity::Tool { id }, crate::content::Part::Tool(tool)) => tool.id == *id,
            (
                PartIdentity::Reasoning {
                    text,
                    truncated_units,
                    created,
                    completed,
                },
                crate::content::Part::Reasoning(reasoning),
            ) => {
                reasoning.text == *text
                    && (reasoning.retained_units < reasoning.units).then_some(reasoning.units)
                        == *truncated_units
                    && reasoning.created == *created
                    && reasoning.completed == *completed
            }
            _ => false,
        })
        .count();
    matches == 1
}

pub(in crate::chat) fn delete_parts_with_focus(
    s: &mut State,
    return_focus: Option<String>,
    targets: Vec<PrunePartTarget>,
) {
    delete_parts_with_anchor(s, None, return_focus.map(ReturnFocus::Control), targets);
}

pub(super) fn delete_parts_with_anchor(
    s: &mut State,
    anchor: Option<String>,
    return_focus: Option<ReturnFocus>,
    targets: Vec<PrunePartTarget>,
) {
    if targets.is_empty() {
        return;
    }
    if targets
        .iter()
        .any(|target| !local_identity_unique(s, target))
    {
        let scope = s.input_scope.clone();
        let (title, message) = if anchor.is_some() {
            (
                "messageItem.actions.deleteTechnicalParts.failedTitle",
                "messageItem.actions.deleteTechnicalParts.failedMessage",
            )
        } else {
            (
                "messagePart.actions.deleteFailedTitle",
                "messagePart.actions.deleteFailedMessage",
            )
        };
        s.transcript_display
            .messages
            .set_error(&scope, title, message, return_focus);
        return;
    }
    start(s, Intent::PruneParts { anchor, targets }, return_focus);
}

pub(crate) fn refresh_after_session_prune(s: &mut State) {
    s.transcript_display.messages.refresh();
    super::super::reader::refresh_after_message_action(s);
    s.revision += 1;
}
