use super::super::{
    Marker, MarkerKind, Timeline, conversation_shown, demanded, filters, owner, search,
};
use super::{Alignment, apply_alignment, cancel_jump, gesture, refuse_filtered_with_origin};
use crate::{
    State,
    chat::{anchors, reader, search_hit::Landing},
    history::Page,
    transport::Command,
};
use codenomad_client::{
    bounded,
    timeline::{Admission, Jump},
};
use rune::Tx;

fn rail_target(t: &Timeline, id: &str) -> Option<Marker> {
    let id = t.folded_tools.get(id).map_or(id, String::as_str);
    t.markers.iter().find(|m| m.id == id).cloned()
}

pub(in crate::timeline) fn select(s: &mut State, id: &str, tx: &mut Tx) {
    if let Some(target) = rail_target(owner(s), id) {
        start(s, target, tx);
    }
}

pub(in crate::timeline) fn retry(s: &mut State, tx: &mut Tx) {
    if let Some(target) = owner(s).jump.retry.take() {
        if target.id.is_empty() {
            search::retry_selected(s, tx);
        } else {
            start(s, target, tx);
        }
    }
}

pub(in crate::timeline) fn seek_message(s: &mut State, message: &str, tx: &mut Tx) {
    start(
        s,
        Marker {
            id: String::new(),
            message: message.into(),
            kind: MarkerKind::User,
            ordinal: 0,
            continued: false,
            omitted_before: false,
            tool: None,
            pending: false,
        },
        tx,
    );
}

fn start(s: &mut State, target: Marker, tx: &mut Tx) {
    gesture(s);
    reader::cancel_page(s);
    cancel_jump(s);
    let serial = owner(s).jump.serial;
    let visible = anchors::visible_rows(s);
    if let Some(index) = visible.iter().position(|row| row.id == target.message) {
        match locate(
            s,
            visible,
            index,
            !s.history_detached,
            &target,
            Origin::Resident,
        ) {
            JumpLanding::Visible(message, key, steps) => {
                owner(s).jump.browse = false;
                if !target.id.is_empty() || !reader::Reader::reuse_search_resume(s, &message) {
                    reader::retarget_pending_resume(s, &message);
                }
                settle(s, &target, (message, key, steps));
                apply_alignment(s, tx);
            }
            JumpLanding::Filtered => refuse_filtered_with_origin(s, !target.id.is_empty()),
            JumpLanding::Missing => retry_jump(s, target),
        }
        return;
    }
    if s.messages.iter().any(|row| row.id == target.message) {
        refuse_filtered_with_origin(s, !target.id.is_empty());
        return;
    }
    let (cancel, cancelled) = bounded(1);
    let command = Command::Anchor(Jump {
        ticket: serial,
        message: target.message.clone(),
        cancelled: cancelled.clone(),
    });
    let Some(commands) = s.commands.clone().filter(|_| owner(s).online) else {
        retry_jump(s, target);
        return;
    };
    reader::await_pending_anchor(s);
    match commands.try_send(command) {
        Ok(()) => {}
        Err(error) if error.is_full() => {
            let command = error.into_inner();
            // A newer click owns the next write even while a superseded one drains.
            crate::platform::spawn(async move {
                crate::platform::reads::cancellable(&cancelled, commands.send(command)).await;
            });
        }
        Err(_) => {
            retry_jump(s, target);
            return;
        }
    }
    let reading = s.transcript_display.reading_mut();
    reading.discard_passage();
    reading.clear_active_jump();
    let j = &mut owner(s).jump;
    j.browse = false;
    j.requested_active = (!target.id.is_empty()).then(|| target.id.clone());
    j.flight = Some((cancel, target));
    filters::reselect(s);
}

fn retry_jump(s: &mut State, target: Marker) {
    if let Some(reader) = &mut s.reader {
        reader.release_pending_anchor();
    }
    if target.id.is_empty() {
        s.transcript_display.search_highlight = None;
    }
    owner(s).jump.retry = Some(target);
}

enum JumpLanding {
    Visible(String, String, usize),
    Filtered,
    Missing,
}

enum Origin {
    Resident,
    Outline,
}

fn locate(
    s: &State,
    rows: &[crate::history::Row],
    row_index: usize,
    at_tail: bool,
    m: &Marker,
    origin: Origin,
) -> JumpLanding {
    let row = &rows[row_index];
    if !anchors::context_visible(s, &row.role) {
        return JumpLanding::Filtered;
    }
    let infer = if at_tail { rows } else { &[] };
    let steps = anchors::steps(s, &row.id);
    if m.id.is_empty() {
        return match s
            .transcript_display
            .search_highlight
            .as_ref()
            .filter(|hit| hit.message == row.id)
            .map_or_else(
                || Landing::Visible(row.id.clone(), 0),
                |hit| hit.landing(s, infer, row, steps),
            ) {
            Landing::Visible(key, reveal) => JumpLanding::Visible(row.id.clone(), key, reveal),
            Landing::Filtered => JumpLanding::Filtered,
            Landing::Missing => JumpLanding::Missing,
        };
    }
    let include_hidden = !m.continued || matches!(origin, Origin::Outline);
    let Some(block) = anchors::blocks(row, steps, include_hidden)
        .into_iter()
        .find(|b| {
            b.marker.kind == m.kind
                && b.marker.ordinal == m.ordinal
                && b.marker.continued == m.continued
        })
    else {
        return JumpLanding::Missing;
    };
    if block
        .part
        .is_some_and(|i| !anchors::part_visible(s, infer, row, i))
    {
        return JumpLanding::Filtered;
    }
    let shown = steps.max(block.reveal);
    let (message, key) = match m.kind {
        MarkerKind::Reasoning => {
            let key = if m.continued {
                // The native tail fragment can be part of a single displayed run.
                block.key
            } else {
                let Some(key) = anchors::reasoning_key(row, shown, m.ordinal, false) else {
                    return JumpLanding::Missing;
                };
                key
            };
            block
                .part
                .and_then(|index| {
                    anchors::collapsed_group_target_at(s, rows, at_tail, row_index, shown, index)
                })
                .unwrap_or_else(|| (row.id.clone(), key))
        }
        MarkerKind::Tool => block
            .part
            .and_then(|index| {
                anchors::collapsed_group_target_at(s, rows, at_tail, row_index, shown, index)
            })
            .unwrap_or_else(|| (row.id.clone(), block.key)),
        _ => (row.id.clone(), block.key),
    };
    JumpLanding::Visible(message, key, block.reveal)
}

fn settle(s: &mut State, m: &Marker, (align_message, key, steps): (String, String, usize)) {
    if steps > 0 {
        anchors::reveal_parts(s, &m.message, steps);
    }
    let highlight = s.transcript_display.search_highlight.as_ref();
    let hit = highlight
        .filter(|hit| m.id.is_empty() && hit.message == m.message)
        .map(|hit| hit.id);
    if hit.is_some() {
        s.transcript_display.mark_search_revealed(&key);
    }
    let resume_hit = hit.filter(|_| s.reader.as_ref().is_some_and(reader::Reader::is_resuming));
    s.transcript_display.reading_mut().discard_passage();
    let t = owner(s);
    t.changed = true;
    t.jump.align = Some(Alignment::Row(align_message, key, hit));
    t.jump.resume_hit = resume_hit;
    t.jump.requested_active = (!m.id.is_empty()).then(|| m.id.clone());
    t.jump.locked = true;
    filters::reselect(s);
}

#[cfg(test)]
pub(in crate::timeline) fn locate_visible_key(
    s: &State,
    rows: &[crate::history::Row],
    row_index: usize,
    at_tail: bool,
    m: &Marker,
    from_outline: bool,
) -> Option<(String, usize)> {
    let origin = if from_outline {
        Origin::Outline
    } else {
        Origin::Resident
    };
    match locate(s, rows, row_index, at_tail, m, origin) {
        JumpLanding::Visible(_, key, reveal) => Some((key, reveal)),
        _ => None,
    }
}

pub(crate) fn admit(s: &mut State, serial: u64, page: Page, admit: Admission) {
    admit_window(s, serial, page, || admit.accept());
}

pub(in crate::timeline) fn admit_window(
    s: &mut State,
    serial: u64,
    page: Page,
    accept: impl FnOnce() -> bool,
) {
    let Some(is_search) = owner(s)
        .jump
        .flight
        .as_ref()
        .map(|(_, target)| target.id.is_empty())
    else {
        return;
    };
    let allowed = if is_search {
        conversation_shown(s) && (search::is_open(s) || crate::settings::show_timeline(s))
    } else {
        demanded(s)
    };
    if !allowed || owner(s).jump.serial != serial || gesture(s).0 {
        return;
    }
    let Some((_cancel, target)) = owner(s).jump.flight.take() else {
        return;
    };
    let visible = anchors::visible_slice(s, &page.rows);
    let landing = if let Some(index) = visible.iter().position(|row| row.id == target.message) {
        locate(
            s,
            visible,
            index,
            page.newer.is_none(),
            &target,
            Origin::Outline,
        )
    } else if page.rows.iter().any(|row| row.id == target.message) {
        JumpLanding::Filtered
    } else {
        JumpLanding::Missing
    };
    match landing {
        JumpLanding::Visible(message, key, steps) => {
            if let Some(reader) = &mut s.reader {
                reader.drain();
            }
            if accept() {
                reader::install_anchor(s, page);
                settle(s, &target, (message, key, steps));
            } else {
                retry_jump(s, target);
            }
        }
        JumpLanding::Filtered => {
            if let Some(reader) = &mut s.reader {
                reader.release_pending_anchor();
            }
            refuse_filtered_with_origin(s, !target.id.is_empty());
        }
        _ => retry_jump(s, target),
    }
}

pub(crate) fn failed(s: &mut State, serial: u64) {
    if owner(s).jump.serial == serial
        && let Some((_, target)) = owner(s).jump.flight.take()
    {
        retry_jump(s, target);
    }
}

pub(crate) fn restore_locked_marker(s: &mut State) {
    let t = owner(s);
    if !t.jump.locked || t.jump.align.is_some() || t.transcript_moved() {
        return;
    }
    let Some(marker) = t
        .jump
        .requested_active
        .as_ref()
        .and_then(|id| rail_target(t, id))
    else {
        return;
    };
    let rows = anchors::visible_rows(s);
    let Some(index) = rows.iter().position(|row| row.id == marker.message) else {
        return;
    };
    if let JumpLanding::Visible(message, key, steps) = locate(
        s,
        rows,
        index,
        !s.history_detached,
        &marker,
        Origin::Resident,
    ) {
        settle(s, &marker, (message, key, steps));
    }
}
