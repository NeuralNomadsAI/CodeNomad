#[cfg(test)]
use super::tools;
use super::{actions::Display, document, tool_groups::Groups};
use crate::{State, content::Part, session_snapshot::Snapshot, strings::locale};
use rune::{El, col};
#[cfg(test)]
use rune_theme_codenomad::layout::Layout;
use rune_theme_codenomad::transcript;

pub(super) const PART_LIMIT: usize = 1000;

mod context;
#[cfg(test)]
mod first_frame_tests;
mod height_estimate;
mod message_row;
mod metadata;
mod row_estimates;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod tests;

pub(super) use height_estimate::estimate_row_height;
use message_row::build_message_with_groups;
pub(crate) use metadata::format_message_timestamp;
pub(crate) use row_estimates::{row_has_visible_content, tail_start_for_visible_rows};

#[cfg(feature = "test-support")]
pub(crate) fn load_scene(s: &mut State) {
    let native = serde_json::from_str(include_str!("../../fixtures/transcript.json"))
        .expect("transcript fixture JSON");
    s.messages = vec![
        crate::history::decode_message(&native)
            .expect("transcript fixture record")
            .into(),
    ];
    s.phase = crate::Phase::Ready;
    crate::settings::fixture_transcript(
        s,
        serde_json::from_str(include_str!("../../fixtures/transcript-settings.json"))
            .expect("transcript fixture preferences"),
    );
}

#[cfg(feature = "test-support")]
pub(crate) fn load_loopback_scene(s: &mut State) {
    s.messages.push(
        crate::Message {
            id: "loopback-fixture".into(),
            role: "assistant".into(),
            completed: true,
            parts: vec![],
            usage: None,
            body: super::links::SAMPLE.into(),
        }
        .into(),
    );
    s.phase = crate::Phase::Ready;
}

pub(super) fn part_window(len: usize, steps: usize) -> (usize, usize) {
    let initial = if len > PART_LIMIT {
        PART_LIMIT / 2
    } else {
        len
    };
    (
        initial.saturating_add(steps.saturating_mul(PART_LIMIT)),
        len.saturating_sub(PART_LIMIT / 2),
    )
}

pub(super) fn paints_row(s: &State, index: usize) -> bool {
    let rows = s.transcript_display.messages.visible(&s.messages);
    rows.get(index).is_some_and(|row| paints_message(s, row))
}

pub(super) fn paints_message(s: &State, row: &crate::Message) -> bool {
    !is_hidden_control_row(row) && super::anchors::context_visible(s, &row.role)
}

pub(super) fn paints_part(s: &State, row: usize, part: usize) -> bool {
    if !paints_row(s, row) {
        return false;
    }
    let row = &s.messages[row];
    let (head, tail) = part_window(row.display_parts().len(), super::anchors::steps(s, &row.id));
    part < head || part >= tail
}

pub(super) fn reasoning_body_visible(s: &State, row: usize, part: usize) -> bool {
    paints_part(s, row, part)
        && super::anchors::reasoning_visible(s)
        && super::tool_groups::Groups::project(s)
            .collapsed_target(s, row, part)
            .is_none()
}

pub(super) fn is_hidden_control_row(m: &crate::Message) -> bool {
    matches!(
        m.role.as_str(),
        "idle" | "synthetic" | "skill" | "agent-switched" | "model-switched" | "location-switched"
    ) || matches!(m.parts.as_slice(), [Part::SubagentReport(_)])
}

fn message_header_focused(s: &State, id: &str) -> bool {
    s.transcript_display
        .focused_key()
        .and_then(super::actions::message_header_focus_owner)
        .is_some_and(|rest| rest == id)
}

#[cfg(test)]
static TEST_ROW_BUILD_ACTIVE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static TEST_ROW_BUILD_COUNTERS: std::sync::Mutex<Vec<(std::thread::ThreadId, usize, usize)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub(super) fn with_row_build_counts<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    use std::sync::atomic::Ordering;
    let me = std::thread::current().id();
    {
        let mut slots = TEST_ROW_BUILD_COUNTERS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slots.retain(|(id, _, _)| *id != me);
        slots.push((me, 0, 0));
    }
    TEST_ROW_BUILD_ACTIVE.fetch_add(1, Ordering::Relaxed);
    struct Reset(std::thread::ThreadId);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_ROW_BUILD_ACTIVE.fetch_sub(1, Ordering::Relaxed);
            let mut slots = TEST_ROW_BUILD_COUNTERS
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            slots.retain(|(id, _, _)| *id != self.0);
        }
    }
    let _reset = Reset(me);
    let value = f();
    let (total, painted) = TEST_ROW_BUILD_COUNTERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(id, _, _)| *id == me)
        .map_or((0, 0), |&(_, total, painted)| (total, painted));
    (value, total, painted)
}

#[cfg(test)]
fn note_test_row_build(nonempty: bool) {
    if TEST_ROW_BUILD_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) == 0 {
        return;
    }
    let me = std::thread::current().id();
    let mut slots = TEST_ROW_BUILD_COUNTERS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((_, total, non_empty)) = slots.iter_mut().find(|(id, _, _)| *id == me) {
        *total += 1;
        *non_empty += usize::from(nonempty);
    }
}

pub fn rows(s: &State, touch: bool) -> El {
    let locale = locale();
    let fmt_locale = crate::strings::format_locale();
    let groups = Groups::project(s);
    let visible = s.transcript_display.messages.visible(&s.messages);
    let estimated_height = estimate_row_height(s, visible);
    let instant = s.phase == crate::Phase::Loading
        || s.reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::provisional)
        || crate::launcher::pending_selection(s).is_some();
    let pending = if s.history_detached {
        &[][..]
    } else {
        s.transcript_display.queue.items()
    };
    let queued: Vec<_> = pending
        .iter()
        .enumerate()
        .filter_map(|(i, item)| (!visible.iter().any(|row| row.id == item.id)).then_some(i))
        .collect();
    let committed = visible.len();
    let count = committed + queued.len();
    let queued = (!queued.is_empty()).then(|| std::rc::Rc::new(queued));
    let queued_index = move |i| queued.as_deref().map_or(&[][..], Vec::as_slice)[i - committed];
    let queued_row = queued_index.clone();
    let row_keys_ver = s.transcript_display.row_keys_version(
        s.revision,
        visible.len(),
        pending.len(),
        &s.input_scope,
    );
    let settling = s.transcript_display.reading().restore_settling();
    let restoring = s
        .reader
        .as_ref()
        .and_then(|reader| reader.restoring_place(settling));
    // Estimates are kept until their version changes: a place to restore renews them.
    let estimates_version = (
        row_estimates::estimates_version(s, row_keys_ver, groups.waiting_fingerprint),
        restoring
            .as_ref()
            .map(|(id, depth)| (id.clone(), depth.to_bits())),
    );
    let groups_est = groups.clone();
    let group_memo = std::cell::RefCell::new(row_estimates::GroupExpansionMemo::default());
    transcript::message_rows_with_estimates(
        count,
        estimated_height,
        instant,
        move |s: &State, i| {
            if i < committed {
                s.messages[i].id.as_str().into()
            } else {
                s.transcript_display.queue.items()[queued_index(i)]
                    .id
                    .as_str()
                    .into()
            }
        },
        move |s: &State, i| {
            let mut memo = group_memo.borrow_mut();
            (i < committed)
                .then(|| s.messages.get(i))
                .flatten()
                .and_then(|row| {
                    // A row not yet measured is placed from its estimate: one shorter than the
                    // depth to restore would land the view past it. A row painting nothing stays so.
                    row_estimates::empty_row_estimate(s, row, i, &groups_est, &mut memo).or_else(
                        || {
                            let (id, depth) = restoring.as_ref()?;
                            (*id == row.id).then_some(depth + 1.0)
                        },
                    )
                })
        },
        estimates_version,
        move |s: &State, i| {
            crate::strings::with_locales(locale, Some(fmt_locale), || {
                if i < committed {
                    let pictures = &s.transcript_display.pictures;
                    pictures.drawing(Some(&s.messages[i].id));
                    let (body, nonempty) =
                        build_message_with_groups(s, &s.messages, i, None, &groups, touch, false);
                    pictures.drawing(None);
                    #[cfg(test)]
                    note_test_row_build(nonempty);
                    super::reading::row(s, s.messages[i].id.clone(), body, nonempty)
                } else {
                    #[cfg(test)]
                    note_test_row_build(true);
                    let item = &s.transcript_display.queue.items()[queued_row(i)];
                    let body = super::queue::message(s, item, touch);
                    super::reading::row(s, item.id.clone(), body, true)
                }
            })
        },
    )
    .key("rows")
    .virtual_rows_version((
        row_keys_ver,
        touch,
        super::tools::reveal_header_actions_global(s, touch),
        super::tools::compact_tool_status(s),
        (!pending.is_empty()).then(|| (super::queue::available(s), super::queue::can_edit(s))),
    ))
}

/// While placement is pending the preview has no permission decisions. Keep the
/// reading line in the same reply without starting any reads for it.
pub fn rows_for_preview(
    s: &State,
    warm: &Snapshot,
    backend: &crate::backend::Backend,
    touch: bool,
) -> El {
    let locale = locale();
    let fmt_locale = crate::strings::format_locale();
    let preview_rows = &warm.messages;
    let place = warm
        .bookmark
        .depth()
        .map(|(id, depth)| (id, depth.to_bits()));
    let reserved = |snap: &Snapshot, row: &crate::Message| {
        let (id, depth) = snap.bookmark.depth()?;
        (row.role == "assistant" && row.id == id).then_some(depth)
    };
    let groups = Groups::project_preview(s, preview_rows);
    let estimated_height = estimate_row_height(s, preview_rows);
    let count = preview_rows.len();
    let first_ptr = preview_rows
        .first()
        .map(|r| std::sync::Arc::as_ptr(r) as usize);
    let last_ptr = preview_rows
        .last()
        .map(|r| std::sync::Arc::as_ptr(r) as usize);
    let session_id = backend.session.clone();
    let owned_backend = backend.clone();
    let estimates_version =
        row_estimates::preview_estimates_version(s, session_id.clone(), count, first_ptr, last_ptr);
    let groups_est = groups.clone();
    let group_memo = std::cell::RefCell::new(row_estimates::GroupExpansionMemo::default());
    transcript::message_rows_with_estimates(
        count,
        estimated_height,
        true,
        move |s: &State, i| {
            crate::launcher::pending_warm_preview(s)
                .and_then(|(snap, _)| snap.messages.get(i))
                .map_or("", |row| row.id.as_str())
                .into()
        },
        move |s: &State, i| {
            let mut memo = group_memo.borrow_mut();
            let (snap, _) = crate::launcher::pending_warm_preview(s)?;
            let row = snap.messages.get(i)?;
            row_estimates::empty_row_estimate(s, row, i, &groups_est, &mut memo)
                .or_else(|| reserved(snap, row).map(|depth| depth + 1.0))
        },
        (estimates_version, place),
        move |s: &State, i| {
            crate::strings::with_locales(locale, Some(fmt_locale), || {
                let Some((snap, _)) = crate::launcher::pending_warm_preview(s) else {
                    return col();
                };
                let Some(row) = snap.messages.get(i) else {
                    return col();
                };
                let (body, nonempty) = build_message_with_groups(
                    s,
                    &snap.messages,
                    i,
                    Some(&owned_backend),
                    &groups,
                    touch,
                    true,
                );
                if nonempty && let Some(depth) = reserved(snap, row) {
                    transcript::reserve_reading_depth(body, depth)
                } else {
                    body
                }
            })
        },
    )
    .key("rows")
    .virtual_rows_version((
        session_id,
        count,
        first_ptr,
        last_ptr,
        place,
        touch,
        super::tools::reveal_header_actions_global(s, touch),
        super::tools::compact_tool_status(s),
    ))
}

#[cfg(test)]
pub fn message(s: &State, i: usize) -> El {
    build_message_with_groups(s, &s.messages, i, None, &Groups::project(s), false, false).0
}
