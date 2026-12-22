use super::{Step, defer_prompt_receipt};
use crate::{Phase, State, chat, content, transport};
use std::sync::Arc;

pub(super) fn handle_history(s: &mut State, messages: Vec<crate::history::Row>) {
    s.composer.clear_optimistic(None);
    s.transcript_display.tool_clock.resume();
    s.conversation_stream_connected = true;
    if let Some(reader) = &mut s.reader {
        reader.clear_sync_undo();
    }
    s.messages = messages;
    s.transcript_display
        .live_shells
        .reconcile_authoritative(&s.messages);
    s.transcript_display.note_session_candidates_changed();
    chat::queue::prune_committed(s);
    s.transcript_display
        .reading_mut()
        .note_content_layout_change();
    (s.composer.chat_hooks().reconcile)(s);
    s.phase = Phase::Ready;
    s.loading_from_connected_workspace = false;
    s.stream_offline = false;
}

pub(super) fn handle_message(s: &mut State, m: crate::Message) {
    s.composer.clear_optimistic(Some(&m.id));
    if let Some(reader) = &mut s.reader {
        reader.clear_sync_undo();
    }
    if let Some(existing) = s
        .messages
        .iter_mut()
        .rev()
        .find(|existing| existing.id == m.id)
    {
        *existing = m.into();
    } else {
        s.messages.push(m.into());
    }
    s.transcript_display
        .live_shells
        .reconcile_authoritative(&s.messages);
    s.transcript_display.note_session_candidates_changed();
    chat::queue::prune_committed(s);
    s.transcript_display
        .reading_mut()
        .note_content_layout_change();
    (s.composer.chat_hooks().reconcile)(s);
}

pub(super) fn handle_inbox(
    s: &mut State,
    items: Vec<codenomad_client::inbox::QueuedPrompt>,
    authoritative: bool,
    fence: Option<codenomad_client::inbox::InboxFence>,
) -> Step {
    if authoritative && let Some(backend) = s.transcript_display.messages.backend() {
        for item in &items {
            if let Some(created) = item.created.filter(|ms| *ms > 0) {
                backend.record_message_created_if_absent(&item.id, created);
            }
        }
    }
    if !authoritative || !chat::queue::receive_authoritative(s, items, fence) {
        return Step::Skip;
    }
    Step::Applied
}

pub(super) fn handle_inbox_delta(
    s: &mut State,
    delta: codenomad_client::inbox::InboxDelta,
    visible: bool,
) -> Step {
    let mut local_changed = false;
    match &delta {
        codenomad_client::inbox::InboxDelta::Upsert(item) => {
            if let (Some(backend), Some(created)) = (
                s.transcript_display.messages.backend(),
                item.created.filter(|ms| *ms > 0),
            ) {
                backend.record_message_created_if_absent(&item.id, created);
            }
            local_changed |= (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &item.id);
            if s.composer.is_optimistic(&item.id) {
                s.composer.clear_optimistic(Some(&item.id));
                if let Some(index) = s.messages.iter().rposition(|row| row.id == item.id) {
                    s.messages.remove(index);
                    s.transcript_display.note_session_candidates_changed();
                    s.revision += 1;
                    local_changed = true;
                }
            } else if s.messages.iter().rev().any(|row| row.id == item.id) {
                return if local_changed {
                    Step::SkipChanged
                } else {
                    Step::Skip
                };
            }
        }
        codenomad_client::inbox::InboxDelta::Delivery { id, .. } => {
            local_changed |= (s.composer.chat_hooks().confirm_unconfirmed_id)(s, id);
        }
        codenomad_client::inbox::InboxDelta::Removed(id) => {
            local_changed |= (s.composer.chat_hooks().confirm_unconfirmed_id)(s, id);
            if s.composer.is_optimistic(id) {
                s.composer.clear_optimistic(Some(id));
                if let Some(index) = s.messages.iter().rposition(|row| row.id == *id) {
                    s.messages.remove(index);
                    s.transcript_display.note_session_candidates_changed();
                    s.revision += 1;
                    local_changed = true;
                }
            }
        }
    }
    if !visible {
        return if local_changed {
            Step::SkipChanged
        } else {
            Step::Skip
        };
    }
    let Some(next) = s.transcript_display.queue.preview_delta(&delta) else {
        return if local_changed {
            Step::SkipChanged
        } else {
            Step::Skip
        };
    };
    chat::reader::preserve_anchor_on_inbox_change(s, &next);
    let replay_replacement = s
        .transcript_display
        .reading()
        .queue_replay_replacement(s.transcript_display.queue.items(), &next);
    s.transcript_display.queue.apply_preview(next);
    s.transcript_display
        .reading_mut()
        .note_queue_layout_change(replay_replacement);
    (s.composer.chat_hooks().reconcile)(s);
    Step::Applied
}

pub(super) fn handle_prompt_acknowledged(
    s: &mut State,
    attempted: String,
    outcome: transport::PromptOutcome,
) {
    let pending = s
        .composer
        .outgoing_attempt()
        .is_some_and(|(id, _)| id == attempted);
    if defer_prompt_receipt(s, &attempted, &outcome) {
        // Settle after the reader lane has applied any already-available proof.
        s.composer.deferred_prompt_receipt = Some((attempted, outcome));
    } else {
        (s.composer.chat_hooks().acknowledge)(s, &attempted, outcome);
        if s.workspace.is_some() && (std::mem::take(&mut s.composer.restored) || pending) {
            chat::capture_workspace(s);
        }
    }
}

pub(super) fn handle_text(
    s: &mut State,
    id: String,
    event: content::TextEvent,
    visible: bool,
    clock: Option<f64>,
) -> Step {
    let Some(row) = s.messages.iter().rposition(|m| m.id == id) else {
        return Step::Skip;
    };
    let paints_row = visible && chat::transcript::paints_row(s, row);
    let delta_part = if let content::TextEvent::Delta { ordinal, .. } = &event {
        let mut texts = s.messages[row]
            .parts
            .iter()
            .enumerate()
            .filter_map(|(i, p)| matches!(p, content::Part::Text(_)).then_some(i));
        match ordinal {
            Some(ordinal) => texts.nth(*ordinal),
            None => texts.next_back(),
        }
    } else {
        None
    };
    let is_excerpt_target =
        s.transcript_display.timeline.excerpt_target_message() == Some(id.as_str());
    let paints_delta = delta_part.is_none_or(|part| chat::transcript::paints_part(s, row, part))
        || is_excerpt_target;
    let had_error = s.history_error;
    let mut applied = false;
    let mut group_neutral = false;
    let mut throttled_delta = false;
    {
        let m = &mut s.messages[row];
        let before_parts_len = m.parts.len();
        let before_delta = match &event {
            content::TextEvent::Delta { ordinal, .. } => match ordinal {
                Some(o) => m
                    .parts
                    .iter()
                    .filter_map(|part| match part {
                        content::Part::Text(t) => Some((
                            !t.text.trim().is_empty(),
                            !m.completed
                                && t.provenance != content::TextProvenance::Closed
                                && chat::document::exceeds_units(
                                    &t.text,
                                    chat::document::TOOL_LIMIT,
                                ),
                        )),
                        _ => None,
                    })
                    .nth(*o),
                None => m.parts.iter().rev().find_map(|part| match part {
                    content::Part::Text(t) => Some((
                        !t.text.trim().is_empty(),
                        !m.completed
                            && t.provenance != content::TextProvenance::Closed
                            && chat::document::exceeds_units(&t.text, chat::document::TOOL_LIMIT),
                    )),
                    _ => None,
                }),
            },
            _ => None,
        };
        let new_text = matches!(&event, content::TextEvent::Delta { text, .. } if !text.trim().is_empty())
            && m.parts
                .iter()
                .rev()
                .find_map(|part| match part {
                    content::Part::Text(t) => Some(t.text.trim().is_empty()),
                    _ => None,
                })
                .unwrap_or(true);
        match content::apply_text(Arc::make_mut(m), &event) {
            Ok(content::TextFit::Applied | content::TextFit::Settlement) => applied = true,
            Ok(content::TextFit::Repair) | Err(_) => s.history_error = true,
            _ => {}
        }
        if let Some((was_nonempty, was_over_limit)) = before_delta
            && m.parts.len() == before_parts_len
            && let content::TextEvent::Delta { ordinal, .. } = &event
        {
            let now_nonempty = match ordinal {
                Some(o) => m
                    .parts
                    .iter()
                    .filter_map(|part| match part {
                        content::Part::Text(t) => Some(!t.text.trim().is_empty()),
                        _ => None,
                    })
                    .nth(*o),
                None => m.parts.iter().rev().find_map(|part| match part {
                    content::Part::Text(t) => Some(!t.text.trim().is_empty()),
                    _ => None,
                }),
            };
            if now_nonempty == Some(was_nonempty) {
                group_neutral = true;
                throttled_delta = was_over_limit && !new_text;
            }
        }
        if new_text && paints_row {
            crate::timeline::structure_changed(s);
        }
    }
    if !matches!(&event, content::TextEvent::Delta { .. }) {
        s.transcript_display.note_non_append_content_change();
    }
    if let Some(reader) = &mut s.reader {
        reader.clear_sync_undo();
    }
    if !applied || !paints_row || (group_neutral && !paints_delta) {
        return if had_error != s.history_error {
            Step::SkipChanged
        } else {
            Step::Skip
        };
    }
    if throttled_delta
        && had_error == s.history_error
        && !is_excerpt_target
        && s.transcript_display.stream_throttle_active(clock)
    {
        s.transcript_display.note_throttled_stream_delta();
        return Step::Skip;
    }
    s.transcript_display.note_in_place_row_update();
    if group_neutral {
        s.transcript_display.note_group_neutral_delta();
    }
    s.transcript_display
        .reading_mut()
        .note_content_layout_change();
    Step::Applied
}

pub(super) fn handle_reasoning(
    s: &mut State,
    id: String,
    event: content::ReasoningEvent,
    visible: bool,
    clock: Option<f64>,
) -> Step {
    let Some(idx) = s.messages.iter().rposition(|m| m.id == id) else {
        return Step::Skip;
    };
    let row_paints = visible && chat::transcript::paints_row(s, idx);
    let before_delta = (|| {
        let content::ReasoningEvent::Delta { ordinal, .. } = &event else {
            return None;
        };
        let row = &s.messages[idx];
        let (part_index, state, was_over_limit) =
            row.parts
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, part)| match part {
                    content::Part::Reasoning(r) if r.ordinal == *ordinal => Some((
                        index,
                        chat::reasoning::delta_header(r),
                        !row.completed
                            && r.provenance != content::TextProvenance::Closed
                            && r.units > chat::document::TOOL_LIMIT,
                    )),
                    _ => None,
                })?;
        Some((row.parts.len(), part_index, state, was_over_limit))
    })();
    let structure = chat::anchors::reasoning_changed(&s.messages, &id, &event);
    let is_delta = matches!(&event, content::ReasoningEvent::Delta { .. });
    content::apply_reasoning(&mut s.messages, &id, &event);
    if !is_delta {
        s.transcript_display.note_non_append_content_change();
    }
    if let Some(reader) = &mut s.reader {
        reader.clear_sync_undo();
    }
    if !row_paints {
        return Step::Skip;
    }
    let is_excerpt_target =
        s.transcript_display.timeline.excerpt_target_message() == Some(id.as_str());
    let row = &s.messages[idx];
    if let Some((before_len, part, before_state, was_over_limit)) = before_delta
        && row.parts.len() == before_len
        && let Some(content::Part::Reasoning(fragment)) = row.parts.get(part)
        && chat::reasoning::delta_header(fragment) == before_state
    {
        if !structure
            && !chat::transcript::reasoning_body_visible(s, idx, part)
            && !is_excerpt_target
        {
            return Step::Skip;
        }
        if !structure
            && !is_excerpt_target
            && was_over_limit
            && s.transcript_display.stream_throttle_active(clock)
        {
            s.transcript_display.note_throttled_stream_delta();
            return Step::Skip;
        }
        s.transcript_display.note_group_neutral_delta();
    }
    s.transcript_display.note_in_place_row_update();
    s.transcript_display
        .reading_mut()
        .note_content_layout_change();
    if structure {
        crate::timeline::structure_changed(s);
    }
    Step::Applied
}

pub(super) fn handle_step_usage(s: &mut State, id: String, usage: content::Usage) -> Step {
    let mut touched = false;
    if let Some(row) = s
        .messages
        .iter_mut()
        .rev()
        .find(|row| row.id == id && !row.completed && row.usage != Some(usage))
    {
        touched = true;
        Arc::make_mut(row).usage = Some(usage);
    }
    if touched {
        s.transcript_display.note_in_place_row_update();
        s.transcript_display.note_group_neutral_delta();
        s.transcript_display
            .reading_mut()
            .note_content_layout_change();
        if let Some(reader) = &mut s.reader {
            reader.clear_sync_undo();
        }
        Step::Applied
    } else {
        Step::Skip
    }
}

pub(super) fn handle_tool(
    s: &mut State,
    id: String,
    tool: Arc<content::Tool>,
    visible: bool,
) -> Step {
    let Some(index) = s.messages.iter().rposition(|row| {
        row.id == id
            && (!row.completed
                || (tool.ended.is_some()
                    && row.parts.iter().any(|part| {
                        matches!(
                            part,
                            content::Part::Tool(existing)
                                if existing.id == tool.id
                                    && matches!(
                                        existing.status.as_str(),
                                        "streaming" | "running"
                                    )
                        )
                    })))
    }) else {
        return Step::Skip;
    };
    let old =
        s.messages[index]
            .parts
            .iter()
            .enumerate()
            .find_map(|(part, content)| match content {
                content::Part::Tool(old) if old.id == tool.id => Some((part, old)),
                _ => None,
            });
    let paints = visible
        && old
            .is_none_or(|(part, old)| chat::tools::tool_delta_visible(s, index, part, old, &tool));
    let (inserted, candidates_changed, group_neutral, non_append_content) = match old {
        None => (true, true, false, true),
        Some((_, old)) => {
            let image_candidate = (old.status == "completed" && !old.pictures.is_empty())
                || (tool.status == "completed" && !tool.pictures.is_empty());
            let task_candidate =
                chat::tools::task::is_task(old) || chat::tools::task::is_task(&tool);
            let candidates_changed = image_candidate || task_candidate;
            let group_neutral = !candidates_changed
                && old.name == tool.name
                && old.part_index == tool.part_index
                && old.status == tool.status
                && old.ended.is_some() == tool.ended.is_some();
            let pure_input_append = !candidates_changed
                && old.status == tool.status
                && old.output == tool.output
                && old.error == tool.error
                && old.metadata == tool.metadata
                && matches!(
                    (&old.input, &tool.input),
                    (
                        serde_json::Value::String(prev),
                        serde_json::Value::String(next),
                    ) if next.len() >= prev.len()
                );
            (false, candidates_changed, group_neutral, !pure_input_append)
        }
    };
    content::install_tool(Arc::make_mut(&mut s.messages[index]), tool);
    if candidates_changed {
        s.transcript_display.note_session_candidates_changed();
    } else if non_append_content {
        s.transcript_display.note_non_append_content_change();
    }
    if let Some(reader) = &mut s.reader {
        reader.clear_sync_undo();
    }
    if !paints {
        return Step::Skip;
    }
    if inserted {
        crate::timeline::structure_changed(s);
    }
    s.transcript_display.note_in_place_row_update();
    if group_neutral {
        s.transcript_display.note_group_neutral_delta();
    }
    s.transcript_display
        .reading_mut()
        .note_content_layout_change();
    Step::Applied
}
