use super::{Marker, owner};
use crate::{
    State,
    chat::{anchors, reader, search_hit::Landing},
    history::Page,
    transport::Command,
};
use codenomad_client::{
    Sender, bounded,
    timeline::{Admission, Jump},
};
use rune::Tx;

pub(super) enum Alignment {
    Row(String, String, Option<u64>),
    Center { hit: u64, clock: f64 },
}

#[derive(Default)]
pub(super) struct Navigation {
    serial: u64,
    flight: Option<(Sender<()>, Marker)>,
    pub(super) align: Option<Alignment>,
    resume_hit: Option<u64>,
    pub(super) retry: Option<Marker>,
    pub(super) filtered: bool,
    filtered_by_rail: bool,
    pub(super) requested_active: Option<String>,
    pub(super) active: Option<String>,
    pub(super) active_version: Option<u64>,
    active_index: Option<(u64, usize)>,
    reading_line_due: Option<f64>,
    locked: bool,
    pub(super) last: super::view::Scroll,
    browse: bool,
}

pub(super) fn clear_browse(s: &mut State) {
    let t = owner(s);
    t.jump.browse = false;
    let mut scroll = t.scroll.get();
    scroll.rail_glide = None;
    scroll.rail_glide_interrupted = false;
    scroll.halt_rail_glide = false;
    t.scroll.set(scroll);
    t.jump.last.rail = scroll.rail;
}

pub(super) fn has_pending_or_locked(s: &State) -> bool {
    let j = &s.transcript_display.timeline.jump;
    j.flight.is_some() || j.locked || j.retry.is_some()
}

pub(super) fn cancel_rail_jump(s: &mut State, clear_locked: bool) -> bool {
    let j = &s.transcript_display.timeline.jump;
    let rail_jump = j.flight.as_ref().is_some_and(|(_, m)| !m.id.is_empty())
        || j.retry.as_ref().is_some_and(|m| !m.id.is_empty())
        || (clear_locked && j.locked && j.requested_active.is_some());
    if rail_jump {
        cancel_jump(s);
        true
    } else if j.filtered && j.filtered_by_rail {
        set_filtered(s, false);
        true
    } else {
        false
    }
}

impl Navigation {
    pub(super) fn has_flight(&self) -> bool {
        self.flight.is_some()
    }

    #[cfg(test)]
    pub(super) fn is_browsing(&self) -> bool {
        self.browse
    }

    #[cfg(test)]
    pub(super) fn is_locked(&self) -> bool {
        self.locked
    }
}

pub(crate) fn cancel_jump(s: &mut State) {
    s.transcript_display.reading_mut().cancel_user_lookup();
    if let Some(hit) = &mut s.transcript_display.search_highlight {
        hit.restore_pending = false;
    }
    if let Some(reader) = &mut s.reader {
        reader.release_pending_anchor();
    }
    set_filtered(s, false);
    let j = &mut owner(s).jump;
    j.serial = j.serial.wrapping_add(1);
    j.flight = None;
    j.align = None;
    j.resume_hit = None;
    j.retry = None;
    j.locked = false;
}

pub(crate) fn input_precedes_admission(s: &State, tx: &mut Tx) -> bool {
    let pending = s.paging || s.transcript_display.timeline.jump.flight.is_some();
    if pending && tx.input_waiting() {
        // Rune polls before dispatching queued input. Let that gesture own the next window.
        tx.wake_after(std::time::Duration::ZERO);
        return true;
    }
    false
}

pub(super) fn cancel_search(s: &mut State) {
    // The match may have finished centering since the filter request was issued.
    if let Some(hit) = &s.transcript_display.search_highlight
        && s.transcript_display.timeline.resuming_search(hit.id)
    {
        reader::Reader::keep_search_position(s);
    }
    let jump = &mut owner(s).jump;
    jump.resume_hit = None;
    if matches!(
        jump.align,
        Some(Alignment::Center { .. } | Alignment::Row(_, _, Some(_)))
    ) {
        jump.align = None;
    }
    if jump
        .flight
        .as_ref()
        .is_some_and(|(_, target)| target.id.is_empty())
        || jump
            .retry
            .as_ref()
            .is_some_and(|target| target.id.is_empty())
    {
        cancel_jump(s);
    } else if jump.locked && jump.requested_active.is_none() {
        jump.locked = false;
        jump.active_version = None;
    }
    set_filtered(s, false);
}

fn rail_target(t: &super::Timeline, id: &str) -> Option<Marker> {
    let id = t.folded_tools.get(id).map_or(id, String::as_str);
    t.markers.iter().find(|m| m.id == id).cloned()
}

pub(super) fn select(s: &mut State, id: &str, tx: &mut Tx) {
    if let Some(target) = rail_target(owner(s), id) {
        start(s, target, tx);
    }
}

pub(super) fn retry(s: &mut State, tx: &mut Tx) {
    if let Some(target) = owner(s).jump.retry.take() {
        if target.id.is_empty() {
            super::search::retry_selected(s, tx);
        } else {
            start(s, target, tx);
        }
    }
}

pub(super) fn seek_message(s: &mut State, message: &str, tx: &mut Tx) {
    start(
        s,
        Marker {
            id: String::new(),
            message: message.into(),
            kind: super::MarkerKind::User,
            ordinal: 0,
            continued: false,
            omitted_before: false,
            tool: None,
            pending: false,
        },
        tx,
    );
}

#[cfg(test)]
impl super::Timeline {
    pub(crate) fn fixture_seek_message(s: &mut State, message: &str, tx: &mut Tx) {
        seek_message(s, message, tx);
    }

    pub(crate) fn fixture_search_result(s: &mut State, count: usize) {
        let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.session = "s".into();
        owner(s).backend = Some(backend);
        super::search::fixture_hits(s, count);
    }
}

#[cfg(test)]
pub(super) fn pending_search(s: &mut State) -> bool {
    matches!(&owner(s).jump.flight, Some((_, marker)) if marker.id.is_empty())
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
            JumpLanding::Missing => owner(s).jump.retry = Some(target),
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
        owner(s).jump.retry = Some(target);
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
            if let Some(reader) = &mut s.reader {
                reader.release_pending_anchor();
            }
            owner(s).jump.retry = Some(target);
            return;
        }
    }
    let j = &mut owner(s).jump;
    j.browse = false;
    j.requested_active = (!target.id.is_empty()).then(|| target.id.clone());
    j.flight = Some((cancel, target));
    super::filters::reselect(s);
}

pub(super) fn refuse_filtered(s: &mut State) {
    refuse_filtered_with_origin(s, false);
}

fn refuse_filtered_with_origin(s: &mut State, from_rail: bool) {
    s.transcript_display.search_highlight = None;
    owner(s).jump.filtered_by_rail = from_rail;
    set_filtered(s, true);
}

pub(super) fn set_filtered(s: &mut State, filtered: bool) {
    if !filtered {
        owner(s).jump.filtered_by_rail = false;
    }
    owner(s).jump.filtered = filtered;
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
        super::MarkerKind::Reasoning => {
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
        super::MarkerKind::Tool => block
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
    let t = owner(s);
    t.changed = true;
    t.jump.align = Some(Alignment::Row(align_message, key, hit));
    t.jump.resume_hit = resume_hit;
    t.jump.requested_active = (!m.id.is_empty()).then(|| m.id.clone());
    t.jump.locked = true;
    super::filters::reselect(s);
}

#[test]
fn filtered_outline_continuation_lands_on_the_native_tail_with_or_without_a_gap() {
    use codenomad_client::timeline::{WindowPosition, project};
    use serde_json::json;
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({"toolCallExpansionDefaults":{"tools":{"read":"hidden"}}}),
    );
    let index = [serde_json::from_value(json!({
        "id":"a","seq":2,"type":"assistant","tools":1,"toolName":"read","text":1000,"reasoning":0,
        "layout":"T-TX","omitted":{"text":0,"reasoning":0,"continues":true}
    }))
    .unwrap()];
    let raw = project(&index, &[], WindowPosition::Historical).unwrap();
    let (markers, _) = super::filters::project(&s, raw);
    let target = markers.iter().find(|m| m.continued).unwrap();
    for (count, native, fragment) in [
        (1000, 501, 501),
        (1000, 1001, 999),
        (1001, 502, 502),
        (1002, 503, 503),
    ] {
        let mut content = vec![json!({"type":"text","text":"visible"}); count];
        if fragment == 999 {
            for part in &mut content[1..999] {
                part["text"] = json!("");
            }
            content[999]["partIndex"] = json!(native);
        }
        let page = crate::history::decode(json!({"status":"window","latest":true,"messages":[{
            "id":"a","type":"assistant","time":{"completed":3},"content":content,
            "continuationPartIndex":native,"priorTurnUsage":{"tokens":{"input":120}}
        }]}))
        .unwrap();
        let local = anchors::blocks(&page.rows[0], 0, false);
        assert_eq!(local.len(), if count > 1000 { 2 } else { 1 });
        if count > 1000 {
            let marker = Marker::from(local[1].marker);
            let JumpLanding::Visible(_, key, 0) =
                locate(&s, &page.rows, 0, false, &marker, Origin::Resident)
            else {
                panic!("missing local continuation");
            };
            assert_eq!(key, format!("fragment-a:{}", count - 500));
        }
        let JumpLanding::Visible(_, key, 0) =
            locate(&s, &page.rows, 0, false, target, Origin::Outline)
        else {
            panic!("missing continuation at native part {native}");
        };
        assert_eq!(key, format!("fragment-a:{fragment}"));
    }
}

pub(crate) fn admit(s: &mut State, serial: u64, page: Page, admit: Admission) {
    admit_window(s, serial, page, || admit.accept());
}

pub(super) fn admit_window(s: &mut State, serial: u64, page: Page, accept: impl FnOnce() -> bool) {
    let Some(is_search) = owner(s)
        .jump
        .flight
        .as_ref()
        .map(|(_, target)| target.id.is_empty())
    else {
        return;
    };
    let allowed = if is_search {
        super::conversation_shown(s)
            && (super::search::is_open(s) || crate::settings::show_timeline(s))
    } else {
        super::demanded(s)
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
                if let Some(reader) = &mut s.reader {
                    reader.release_pending_anchor();
                }
                owner(s).jump.retry = Some(target);
            }
        }
        JumpLanding::Filtered => {
            if let Some(reader) = &mut s.reader {
                reader.release_pending_anchor();
            }
            refuse_filtered_with_origin(s, !target.id.is_empty());
        }
        _ => {
            if let Some(reader) = &mut s.reader {
                reader.release_pending_anchor();
            }
            owner(s).jump.retry = Some(target);
        }
    }
}

pub(crate) fn failed(s: &mut State, serial: u64) {
    let j = &mut owner(s).jump;
    if j.serial == serial
        && let Some((_, target)) = j.flight.take()
    {
        j.retry = Some(target);
        if let Some(reader) = &mut s.reader {
            reader.release_pending_anchor();
        }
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

fn gesture(s: &mut State) -> (bool, bool) {
    let t = owner(s);
    let observed = t.scroll.get();
    let previous = std::mem::replace(&mut t.jump.last, observed);
    let rail_moved = previous.rail != observed.rail;
    let transcript_moved = previous.transcript != observed.transcript;
    let last_rail = observed.wheel_last_rail.unwrap_or(observed.last_hand_rail);
    let mut view_changed = false;
    if transcript_moved {
        let j = &owner(s).jump;
        view_changed = j.filtered || j.retry.is_some();
        cancel_jump(s);
    }
    if rail_moved && (!transcript_moved || last_rail) {
        owner(s).jump.browse = true;
    } else if transcript_moved {
        owner(s).jump.browse = false;
    }
    (transcript_moved, view_changed)
}

pub(super) fn hand_scrolled(s: &mut State, rail: bool) {
    if rail {
        owner(s).jump.browse = true;
    } else {
        cancel_jump(s);
        owner(s).jump.browse = false;
    }
}

impl super::Timeline {
    fn transcript_moved(&self) -> bool {
        self.scroll.get().transcript != self.jump.last.transcript
    }

    pub(crate) fn resuming_search(&self, id: u64) -> bool {
        self.jump.resume_hit == Some(id) && !self.transcript_moved()
    }

    pub(crate) fn resume_centering(&mut self, id: u64) -> bool {
        // The search jump owns the passage until a gesture, even after its center command
        // has been consumed and before the viewport has reported its new position.
        if !self.jump.locked || self.jump.requested_active.is_some() || self.transcript_moved() {
            return false;
        }
        self.jump.resume_hit = Some(id);
        true
    }
}

pub(crate) fn restore_search(s: &mut State) {
    let t = owner(s);
    let moved = t.transcript_moved();
    let resume_hit = t.jump.resume_hit.take();
    let Some(hit) = s.transcript_display.search_highlight.as_mut() else {
        return;
    };
    if (!std::mem::take(&mut hit.restore_pending) && resume_hit != Some(hit.id)) || moved {
        return;
    }
    let hit = hit.clone();
    owner(s).jump.align = None;
    let landing = {
        let visible = anchors::visible_rows(s);
        let infer = if s.history_detached { &[] } else { visible };
        if let Some(row) = visible.iter().find(|row| row.id == hit.message) {
            hit.landing(s, infer, row, anchors::steps(s, &row.id))
        } else if s.messages.iter().any(|row| row.id == hit.message) {
            Landing::Filtered
        } else {
            Landing::Missing
        }
    };
    match landing {
        Landing::Visible(key, steps) => {
            anchors::reveal_parts(s, &hit.message, steps);
            s.transcript_display.mark_search_revealed(&key);
            owner(s).jump.align = Some(Alignment::Row(hit.message, key, Some(hit.id)));
        }
        Landing::Filtered => refuse_filtered(s),
        Landing::Missing => {}
    }
}

pub(super) fn apply_alignment(s: &mut State, tx: &mut Tx) -> bool {
    let Some(alignment) = owner(s).jump.align.take() else {
        return false;
    };
    if !matches!(alignment, Alignment::Row(_, _, None))
        && s.reader
            .as_ref()
            .is_some_and(reader::Reader::has_pending_scroll)
    {
        owner(s).jump.align = Some(alignment);
        return false;
    }
    let (message, key, hit) = match alignment {
        Alignment::Row(message, key, hit) => (message, key, hit),
        Alignment::Center { hit, clock } => {
            if !super::conversation_shown(s) {
                return false;
            }
            if clock == tx.clock() || tx.input_waiting() {
                owner(s).jump.align = Some(alignment);
                return false;
            }
            let Some(target) = s
                .transcript_display
                .search_highlight
                .as_ref()
                .filter(|h| h.id == hit)
            else {
                return false;
            };
            tx.scroll_center_in_instant(
                "history",
                &format!("{}/history-search-match", target.message),
            );
            s.transcript_display
                .reading_mut()
                .note_programmatic_scroll();
            return true;
        }
    };
    owner(s).keep_passage_deferred = None;
    tx.instant();
    tx.scroll_key_to(
        if key == message {
            key
        } else {
            format!("{message}/{key}")
        },
        0.0,
    );
    if let Some(hit) = hit {
        // The row scroll wins this layout pass. Center its mounted match on the next frame.
        owner(s).jump.align = Some(Alignment::Center {
            hit,
            clock: tx.clock(),
        });
        s.transcript_display
            .reading_mut()
            .note_programmatic_scroll();
        tx.wake_after(std::time::Duration::ZERO);
    }
    reader::set_timeline_position(s, message);
    true
}

const READING_LINE_SETTLE: f64 = 0.08;

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let same_frame_wheel = {
        let t = owner(s);
        let mut scroll = t.scroll.get();
        let same_frame = scroll
            .wheel_pending_commit
            .is_some_and(|clock| clock == tx.clock() && tx.input_waiting());
        if !same_frame {
            scroll.wheel_pending_commit = None;
            scroll.rail_wheel.clear_frame();
            t.scroll.set(scroll);
        }
        same_frame
    };
    let (transcript_moved, moved) = gesture(s);
    let mut halted = false;
    {
        let t = owner(s);
        let mut scroll = t.scroll.get();
        let mut dirty = !same_frame_wheel && scroll.wheel_last_rail.take().is_some();
        if scroll.halt_rail_glide {
            scroll.halt_rail_glide = false;
            scroll.rail_glide = None;
            scroll.rail_glide_interrupted = false;
            scroll.rail_glide_stalled_at = None;
            let at = scroll.at.offset[1];
            scroll.programmatic_rail = Some(at);
            dirty = true;
            rune_theme_codenomad::timeline::scroll_rail_to(at, tx);
            halted = true;
        }
        if dirty {
            t.scroll.set(scroll);
        }
    }
    let aligned = apply_alignment(s, tx);
    let rail_mounted = super::demanded(s) && !s.transcript_display.timeline.markers.is_empty();
    if !rail_mounted {
        owner(s).jump.reading_line_due = None;
        return moved || halted || aligned;
    }
    let bounds = s.tool_diff_preferences.history_bounds.get();
    let now = tx.clock();
    let t = owner(s);
    let active_scroll = transcript_moved
        && matches!(
            t.scroll.get().viewport.source,
            rune_theme_codenomad::timeline::ScrollSource::Direct
                | rune_theme_codenomad::timeline::ScrollSource::Momentum
        );
    let active_changed = if t.jump.locked || t.jump.flight.is_some() {
        t.jump.reading_line_due = None;
        false
    } else if active_scroll {
        let due = now + READING_LINE_SETTLE;
        t.jump.reading_line_due = Some(due);
        tx.wake_at(due);
        false
    } else if let Some(due) = t.jump.reading_line_due
        && now < due
    {
        tx.wake_at(due);
        false
    } else {
        t.jump.reading_line_due = None;
        let next = t.reading_line.first(bounds);
        if next != t.jump.requested_active || t.jump.active_version != Some(t.version) {
            t.jump.requested_active = next;
            t.jump.active_version = Some(t.version);
            let marker = t
                .jump
                .requested_active
                .as_deref()
                .and_then(|id| super::filters::visible_id(t, id));
            let changed = t.jump.active != marker;
            t.jump.active = marker;
            changed
        } else {
            false
        }
    };
    moved || halted || aligned || active_changed
}

pub(crate) fn poll_reveal(s: &mut State, tx: &mut Tx, commit_pending: bool) {
    let rail_mounted = super::demanded(s) && !s.transcript_display.timeline.markers.is_empty();
    if !rail_mounted || s.transcript_display.timeline.jump.browse {
        return;
    }
    // Runs at the end of `crate::poll` once every subsystem's `changed` is known: defer reveal
    // whenever any subsystem will cause `crate::poll` to call `tx.instant()` (which snaps
    // `Tx::scroll_to` glides) or when queued native input is waiting.
    let _ = reveal_active(s, tx, commit_pending || tx.input_waiting());
}

fn halt_obsolete_glide(
    t: &mut super::Timeline,
    at: rune_theme_codenomad::timeline::ScrollPosition,
    tx: &mut Tx,
) {
    let mut scroll = t.scroll.get();
    let Some(old_aim) = scroll.rail_glide else {
        return;
    };
    let clamped = old_aim.clamp(0.0, at.max[1].max(0.0));
    if (at.offset[1] - clamped).abs() <= 0.5 {
        scroll.rail_glide = None;
        scroll.rail_glide_interrupted = false;
        scroll.rail_glide_stalled_at = None;
        scroll.halt_rail_glide = false;
        t.scroll.set(scroll);
        return;
    }
    if tx.input_waiting() {
        tx.wake_after(std::time::Duration::ZERO);
        return;
    }
    scroll.rail_glide = None;
    scroll.rail_glide_interrupted = false;
    scroll.rail_glide_stalled_at = None;
    scroll.halt_rail_glide = false;
    scroll.programmatic_rail = Some(at.offset[1]);
    t.scroll.set(scroll);
    rune_theme_codenomad::timeline::scroll_rail_to(at.offset[1], tx);
}

const RAIL_GLIDE_WATCHDOG: std::time::Duration = std::time::Duration::from_millis(50);

pub(super) fn reveal_active(s: &mut State, tx: &mut Tx, input_waiting: bool) -> bool {
    let t = owner(s);
    let at = t.scroll.get().at;
    let index = match t.jump.active.as_deref() {
        None => {
            t.jump.active_index = None;
            halt_obsolete_glide(t, at, tx);
            return false;
        }
        Some(active) => {
            let cached = t
                .jump
                .active_index
                .filter(|&(version, idx)| {
                    version == t.version && t.markers.get(idx).is_some_and(|m| m.id == active)
                })
                .map(|(_, idx)| idx);
            let Some(idx) = cached.or_else(|| t.markers.iter().position(|m| m.id == active)) else {
                t.jump.active_index = None;
                halt_obsolete_glide(t, at, tx);
                return false;
            };
            t.jump.active_index = Some((t.version, idx));
            idx
        }
    };
    let Some(target) = rune_theme_codenomad::timeline::reveal_target(index, at) else {
        halt_obsolete_glide(t, at, tx);
        return false;
    };
    let mut current = t.scroll.get();
    if current
        .rail_glide
        .is_some_and(|aim| (aim - target).abs() <= 0.5)
    {
        if (at.offset[1] - current.rail_glide_last).abs() > 0.01 {
            current.rail_glide_last = at.offset[1];
            current.rail_glide_stalled_at = None;
            t.scroll.set(current);
            tx.wake_after(RAIL_GLIDE_WATCHDOG);
            return false;
        }
        let now = tx.clock();
        if current
            .rail_glide_stalled_at
            .is_none_or(|stalled_at| stalled_at == now)
        {
            current.rail_glide_stalled_at = Some(now);
            t.scroll.set(current);
            tx.wake_after(RAIL_GLIDE_WATCHDOG);
            return false;
        }
    }
    // Defer reveal while queued native input is waiting or a poll commit is pending; glide rather
    // than jumping so concurrent touch pans (`TouchEffect::Pan`) and `WheelOwner::Vertical` bursts
    // preserve `by_hand` and transition cleanly into `browse` instead of being overwritten. Under
    // `reduced_motion`, Rune 1d78d5688 converts glides to instant jumps.
    if input_waiting {
        tx.wake_after(std::time::Duration::ZERO);
        return false;
    }
    rune_theme_codenomad::timeline::glide_rail_to(target, tx);
    let mut scroll = t.scroll.get();
    scroll.programmatic_rail = Some(target);
    scroll.rail_glide = Some(target);
    scroll.rail_glide_last = at.offset[1];
    scroll.rail_glide_stalled_at = None;
    scroll.rail_glide_interrupted = false;
    scroll.halt_rail_glide = false;
    t.scroll.set(scroll);
    tx.wake_after(RAIL_GLIDE_WATCHDOG);
    true
}
