use super::{Bookmark, Jump, Passage};
use crate::State;
use rune::{El, Tx};
pub(crate) fn passage_target(s: &State) -> Option<(String, f32)> {
    let reading = s.transcript_display.reading();
    // Scroll observers can run before the newly visible row reports its passage.
    if !reading.following
        && reading.top_is_fresh()
        && let (Some((message, _, _)), Some(passage)) = (&reading.top, &reading.passage)
        && *message == passage.message
        && passage
            .mode
            .is_none_or(|row| crate::settings::transcript_mode(s, row) != "hidden")
    {
        let group = matches!(
            passage.mode,
            Some(
                crate::settings::TranscriptRow::Tool(_)
                    | crate::settings::TranscriptRow::Thinking
                    | crate::settings::TranscriptRow::Groups
            )
        )
        .then(|| {
            super::super::tool_groups::Groups::project(s).collapsed_anchor(s, message, &passage.key)
        })
        .flatten();
        if let Some(anchor) = group {
            // Keep small reading offsets (within a header's height) intact so toggling groups
            // does not jump, but reset deep offsets inside a long collapsed fragment so the
            // short group header is never pushed off-screen above the viewport.
            let offset = if passage.offset < -24.0 {
                0.0
            } else {
                passage.offset
            };
            Some((anchor, offset))
        } else {
            Some((format!("{message}/{}", passage.key), passage.offset))
        }
    } else {
        None
    }
}

impl crate::transcript_state::Display {
    pub(crate) fn passage_target(&self, s: &State) -> Option<(String, f32)> {
        passage_target(s)
    }

    pub(crate) fn keep_passage(&self, s: &State, tx: &mut Tx) {
        keep_passage(s, tx);
    }
}

pub(crate) fn keep_passage(s: &State, tx: &mut Tx) {
    if s.paging
        || s.reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::defers_scroll)
        || s.transcript_display.reading().awaiting_wheel_replay()
        || s.transcript_display.reading().has_pending_user_jump()
        || s.transcript_display.reading().has_paging_key_at(tx.clock())
        || s.transcript_display.timeline.blocks_passage_reflow()
    {
        return;
    }
    if let Some((key, offset)) = passage_target(s) {
        s.transcript_display.reading().note_programmatic_scroll();
        tx.scroll_key_to(key, offset);
    }
}

pub(in crate::chat) fn passage(
    s: &State,
    body: El,
    message: &str,
    key: String,
    mode: Option<crate::settings::TranscriptRow>,
    marker: Option<codenomad_client::timeline::Marker<'_>>,
) -> El {
    let body = body.key(key.clone());
    if crate::launcher::pending_selection(s).is_some() {
        return body;
    }
    let scope = s.input_scope.clone();
    let message = message.to_owned();
    let observe = move |s: &mut State, [_, y, _, height]: [f32; 4], tx: &mut Tx| {
        if s.current_scope(&scope) {
            let [_, top, _, viewport] = s.tool_diff_preferences.history_bounds.get();
            let reading = s.transcript_display.reading_mut();
            if viewport > 0.0 && y <= top && y + height > top {
                reading.passage = Some(Passage {
                    message: message.clone(),
                    key: key.clone(),
                    offset: y - top,
                    mode,
                });
            } else if reading
                .passage
                .as_ref()
                .is_some_and(|old| old.message == message && old.key == key)
            {
                reading.passage = None;
            }
        }
        tx.live_only();
    };
    if let Some(marker) = marker {
        crate::timeline::watch_block(s, marker, body, observe)
    } else {
        body.on_drawn_layout_tx(observe)
    }
}
fn user_position(s: &State) -> Option<&str> {
    let reading = s.transcript_display.reading();
    reading.active_jump().or_else(|| {
        (!reading.following || s.history_detached).then_some(reading.top.as_ref()?.0.as_str())
    })
}

pub(super) fn user_target(s: &State, previous: bool) -> Option<String> {
    let visible = crate::chat::anchors::visible_rows(s);
    let current = user_position(s);
    let position = current.and_then(|id| visible.iter().position(|row| row.id == id));
    // A pending jump outside the window must advance from its target in the outline.
    if position.is_none() && s.transcript_display.reading().active_jump().is_some() {
        return None;
    }
    let rows = if previous {
        &visible[..position.unwrap_or(visible.len())]
    } else {
        &visible[position? + 1..]
    };
    let user = |row: &&crate::history::Row| row.role == "user";
    (if previous {
        rows.iter().rev().find(user)
    } else {
        rows.iter().find(user)
    })
    .map(|row| row.id.clone())
}

fn outline_user_target(
    entries: &[codenomad_client::timeline::Entry],
    boundary: Option<&str>,
    current: Option<&str>,
    steps: &[bool],
) -> Option<String> {
    use codenomad_client::timeline::Kind;
    // The broker filters by sequence. Only an exact boundary can shorten a pending index.
    let visible = boundary
        .and_then(|id| entries.iter().position(|row| row.id == id))
        .map_or(entries, |cut| &entries[..cut]);
    let position = match current {
        Some(id) => visible.iter().position(|row| row.id == id)?,
        None => visible.len(),
    };
    // Visit each side once. Reversing direction retraces users, skipping an assistant origin.
    let user = |row: &&codenomad_client::timeline::Entry| row.kind == Kind::User;
    let mut earlier = visible[..position].iter().rev().filter(user);
    let mut later = visible[(position + 1).min(visible.len())..]
        .iter()
        .filter(user);
    let mut back = Vec::new();
    let mut forward = Vec::new();
    let origin = visible.get(position).filter(user);
    let mut cursor = None;
    for &previous in steps {
        let (next, retrace) = if previous {
            (back.pop().or_else(|| earlier.next()), &mut forward)
        } else {
            (forward.pop().or_else(|| later.next()), &mut back)
        };
        if let Some(row) = next {
            retrace.extend(cursor.replace(row).or(origin));
        }
    }
    cursor.map(|row| row.id.clone())
}

fn can_read(s: &State) -> bool {
    !s.screen.is_launcher()
        && !crate::git::has_preview(s)
        && !crate::files::has_preview(s)
        && !crate::workspace::mission_has_reader(s)
        && matches!(s.phase, crate::Phase::Ready | crate::Phase::Streaming)
        && s.reader
            .as_ref()
            .is_none_or(|r| !r.reconnect_sync_pending())
}

fn in_window(s: &State, id: &str) -> bool {
    crate::chat::anchors::visible_rows(s)
        .iter()
        .any(|row| row.id == id)
}

fn outside_window(s: &State, previous: bool) -> bool {
    let more = if previous {
        s.can_older
    } else {
        s.history_detached
    };
    s.reader.is_some()
        && (more
            || s.transcript_display
                .reading()
                .active_jump()
                .is_some_and(|id| !in_window(s, id)))
}

fn current_lookup(s: &State) -> bool {
    let reading = s.transcript_display.reading();
    reading.lookup.as_ref().is_some_and(|jump| {
        s.current_scope(&jump.scope)
            && jump.manual_seq == reading.manual_scroll_seq()
            && jump.position.as_deref() == user_position(s)
    })
}

pub(crate) fn can_jump_user(s: &State, previous: bool) -> bool {
    can_read(s)
        && (current_lookup(s) || user_target(s, previous).is_some() || outside_window(s, previous))
}

fn reveal(s: &mut State, id: String, tx: &mut Tx) {
    crate::chat::reader::cancel_page(s);
    crate::timeline::cancel_jump(s);
    let resident = in_window(s, &id);
    let reading = s.transcript_display.reading_mut();
    reading.set_jump(id.clone());
    reading.resize_anchor = None;
    reading.frame_restore = None;
    if resident {
        reading.mark_jump_in_flight();
        reading.following = false;
        reading.top = Some((id.clone(), 0.0, 0.0));
        reading.top_manual_seq = reading.scroll_state.get().manual_seq;
        reading.note_programmatic_scroll();
        crate::chat::reader::retarget_pending_resume(s, &id);
        tx.scroll_key_to(id, 0.0);
        tx.instant();
    } else if let Some(reader) = &mut s.reader {
        reader.resume_watching(Bookmark::Message { id, offset: 0.0 }, reading);
    }
}

pub(crate) fn jump_commit_probe(s: &State) -> Option<El> {
    let reading = s.transcript_display.reading();
    let cur = reading.scroll_state.get();
    let flight = reading
        .jump_in_flight
        .filter(|flight| cur.seq == flight.scroll_seq && cur.manual_seq == flight.manual_seq)?;
    let id = flight.id;
    let scope = reading.scope();
    Some(
        rune_theme_codenomad::layout::layout_probe(format!("reading-jump-commit-{id}")).on_mount(
            move |s: &mut State, tx| {
                tx.live_only();
                let reading = s.transcript_display.reading_mut();
                if reading.same_scope(&scope)
                    && reading
                        .jump_in_flight
                        .is_some_and(|current| current.id == id)
                {
                    reading.jump_in_flight = None;
                }
            },
        ),
    )
}

pub(crate) fn jump_user(s: &mut State, previous: bool, tx: &mut Tx) -> bool {
    if !can_jump_user(s, previous) {
        return false;
    }
    if current_lookup(s)
        && let Some(jump) = &mut s.transcript_display.reading_mut().lookup
    {
        if jump.steps.len() >= crate::history::MAX_ROWS {
            return false;
        }
        jump.steps.push(previous);
        return true;
    }
    if let Some(id) = user_target(s, previous) {
        reveal(s, id, tx);
        return true;
    }
    let current = user_position(s);
    if let Some(outline) = s.transcript_display.timeline.current_outline()
        && let Some(id) = outline_user_target(
            &outline.entries,
            s.transcript_display.messages.boundary(),
            current,
            &[previous],
        )
    {
        reveal(s, id, tx);
        return true;
    }
    let Some(backend) = s.composer.picker.backend().cloned() else {
        return false;
    };
    let position = current.map(str::to_owned);
    crate::timeline::cancel_jump(s);
    let revision = s.transcript_display.timeline.outline_revision();
    let (send, recv) = codenomad_client::bounded(1);
    let wake = s.wake.clone();
    s.transcript_display.reading_mut().lookup = Some(Jump {
        scope: s.input_scope.clone(),
        position,
        manual_seq: s.transcript_display.reading().manual_scroll_seq(),
        steps: vec![previous],
        result: recv,
    });
    crate::platform::spawn(async move {
        let outline = codenomad_client::runtime::until_closed(
            &send,
            backend.read_outline_cached(&revision, None, None, |_| ()),
        )
        .await;
        if send.try_send(outline.and_then(Result::ok)).is_ok() {
            wake();
        }
    });
    true
}

pub(crate) fn poll_jump(s: &mut State, tx: &mut Tx) -> bool {
    let Some(jump) = &s.transcript_display.reading().lookup else {
        return false;
    };
    if !current_lookup(s) || !can_read(s) {
        s.transcript_display.reading_mut().cancel_user_lookup();
        return false;
    }
    if jump.result.is_empty() {
        return false;
    }
    if tx.input_waiting() {
        tx.wake_after(std::time::Duration::ZERO);
        return false;
    }
    if let Ok(Some(outline)) = jump.result.try_recv()
        && let Some(id) = outline_user_target(
            &outline.entries,
            s.transcript_display.messages.boundary(),
            jump.position.as_deref(),
            &jump.steps,
        )
    {
        reveal(s, id, tx);
        return true;
    }
    s.transcript_display.reading_mut().cancel_user_lookup();
    false
}
