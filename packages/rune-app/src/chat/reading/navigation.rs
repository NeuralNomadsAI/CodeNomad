use super::{Bookmark, Jump, Passage};
use crate::State;
use rune::{El, Tx};
pub(crate) fn passage_target(s: &State) -> Option<(String, f32)> {
    let reading = s.transcript_display.reading();
    if !reading.following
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

pub(crate) fn keep_passage(s: &State, tx: &mut Tx) {
    if s.reader
        .as_ref()
        .is_some_and(crate::chat::reader::Reader::defers_scroll)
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
    previous: bool,
) -> Option<String> {
    use codenomad_client::timeline::Kind;
    let visible = match boundary {
        Some(boundary) => {
            &entries[..codenomad_client::history::before_revert(entries, boundary, |row| &row.id)]
        }
        None => entries,
    };
    let position = current.and_then(|id| visible.iter().position(|row| row.id == id));
    if previous {
        visible[..position.unwrap_or(visible.len())]
            .iter()
            .rev()
            .find(|row| row.kind == Kind::User)
    } else {
        position.and_then(|i| visible[i + 1..].iter().find(|row| row.kind == Kind::User))
    }
    .map(|row| row.id.clone())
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

fn outside_window(s: &State, previous: bool) -> bool {
    s.reader.is_some()
        && if previous {
            s.can_older
        } else {
            s.history_detached
        }
}

pub(crate) fn can_jump_user(s: &State, previous: bool) -> bool {
    can_read(s) && (user_target(s, previous).is_some() || outside_window(s, previous))
}

fn reveal(s: &mut State, id: String, tx: &mut Tx) {
    crate::chat::reader::cancel_page(s);
    crate::timeline::cancel_jump(s);
    let in_window = crate::chat::anchors::visible_rows(s)
        .iter()
        .any(|row| row.id == id);
    let reading = s.transcript_display.reading_mut();
    reading.set_jump(id.clone());
    reading.resize_anchor = None;
    reading.frame_restore = None;
    if in_window {
        reading.note_programmatic_scroll();
        tx.scroll_key_to(id, 0.0);
        tx.instant();
    } else if let Some(reader) = &mut s.reader {
        reader.resume(Bookmark::Message { id, offset: 0.0 });
    }
}

pub(crate) fn jump_user(s: &mut State, previous: bool, tx: &mut Tx) -> bool {
    if !can_jump_user(s, previous) {
        return false;
    }
    s.transcript_display.reading_mut().lookup = None;
    if let Some(id) = user_target(s, previous) {
        reveal(s, id, tx);
        return true;
    }
    let current = user_position(s).map(str::to_owned);
    let boundary = s.transcript_display.messages.boundary().map(str::to_owned);
    if let Some(outline) = s.transcript_display.timeline.current_outline()
        && let Some(id) = outline_user_target(
            &outline.entries,
            boundary.as_deref(),
            current.as_deref(),
            previous,
        )
    {
        reveal(s, id, tx);
        return true;
    }
    let Some(backend) = s.composer.picker.backend().cloned() else {
        return false;
    };
    let revision = s.transcript_display.timeline.outline_revision();
    let (send, recv) = codenomad_client::bounded(1);
    let wake = s.wake.clone();
    s.transcript_display.reading_mut().lookup = Some(Jump {
        scope: s.input_scope.clone(),
        position: current.clone(),
        result: recv,
    });
    crate::platform::spawn(async move {
        let outline = codenomad_client::runtime::until_closed(
            &send,
            backend.read_outline_cached(&revision, None, None, |_| ()),
        )
        .await;
        let id = if let Some(Ok(outline)) = outline {
            outline_user_target(
                &outline.entries,
                boundary.as_deref(),
                current.as_deref(),
                previous,
            )
        } else {
            None
        };
        if send.try_send(id).is_ok() {
            wake();
        }
    });
    true
}

pub(crate) fn poll_jump(s: &mut State, tx: &mut Tx) -> bool {
    let reading = s.transcript_display.reading_mut();
    let Some(id) = reading
        .lookup
        .as_ref()
        .and_then(|jump| jump.result.try_recv().ok())
    else {
        return false;
    };
    let Some(jump) = reading.lookup.take() else {
        return false;
    };
    if s.current_scope(&jump.scope)
        && user_position(s) == jump.position.as_deref()
        && can_read(s)
        && let Some(id) = id
    {
        reveal(s, id, tx);
        return true;
    }
    false
}
