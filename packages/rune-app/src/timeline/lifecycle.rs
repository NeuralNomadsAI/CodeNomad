use super::{RebindState, Timeline, WidthProbe, cancel_jump, navigation, owner, search};
use crate::{State, transport::Event};
use std::collections::HashMap;

pub(crate) fn structure_changed(s: &mut State) {
    owner(s).changed = true;
}

pub(crate) fn first_window_visible(s: &mut State) {
    let timeline = owner(s);
    timeline.online = true;
    timeline.refresh = true;
    timeline.changed = true;
}

pub(crate) fn filters_changed(s: &mut State) {
    s.rail_filter_revision = s.rail_filter_revision.wrapping_add(1);
    crate::timeline::owner(s).backfill.arm(true);
    (s.wake)();
}

pub(super) fn cancel_scan(t: &mut Timeline) {
    t.revision.invalidate();
    t.scan = None;
}

pub(super) fn revoke_outline(t: &mut Timeline) {
    t.outline = None;
    t.markers.clear();
    t.folded.clear();
    t.folded_tools.clear();
    t.rail.reset_kept();
    t.has_raw_markers = false;
    t.version = t.version.wrapping_add(1);
    t.index_changed = true;
    t.changed = true;
}

fn invalidate_outline(s: &mut State) {
    let t = owner(s);
    cancel_scan(t);
    revoke_outline(t);
    t.previews = Default::default();
    t.cold_only = true;
    t.refresh = true;
    t.outline_error = false;
    t.projection_error = false;
    if let Some((clock, seen)) = &mut t.mutation {
        *seen = clock.get();
    }
    crate::timeline::owner(s).backfill.cancel(false);
    cancel_jump(s);
    search::invalidate(s);
}

pub(crate) fn sync_outline_mutation(s: &mut State) -> bool {
    if owner(s)
        .mutation
        .as_ref()
        .is_some_and(|(clock, seen)| clock.get() != *seen)
    {
        invalidate_outline(s);
        true
    } else {
        false
    }
}

pub(super) fn drop_uncacheable_outline(t: &mut Timeline) -> bool {
    // A departed view can retain only a cache-sized completed index.
    if t.outline.as_ref().is_some_and(|index| !index.cacheable) {
        t.outline = None;
        t.markers = Vec::new();
        t.folded = HashMap::new();
        t.folded_tools = HashMap::new();
        t.rail.reset_kept();
        t.has_raw_markers = false;
        t.resident = Vec::new();
        t.version = t.version.wrapping_add(1);
        t.changed = true;
        true
    } else {
        false
    }
}

pub(crate) fn suspend(s: &mut State) {
    suspend_view(s, false);
}

pub(super) fn suspend_view(s: &mut State, keep_outline: bool) {
    crate::timeline::owner(s).backfill.cancel(false);
    if !keep_outline {
        search::close(s);
    }
    cancel_jump(s);
    navigation::clear_browse(s);
    s.transcript_display.reading_mut().discard_passage();
    let t = owner(s);
    t.visible = false;
    t.live = false;
    t.rail_bounds.0.set([0.0; 4]);
    t.previews.hide();
    cancel_scan(t);
    t.refresh = true;
    if !keep_outline {
        drop_uncacheable_outline(t);
    }
}

pub(crate) fn go_offline(s: &mut State) {
    crate::timeline::owner(s).backfill.cancel(false);
    let t = owner(s);
    cancel_scan(t);
    t.previews = Default::default();
    t.online = false;
    t.refresh = true;
    cancel_jump(s);
    search::invalidate(s);
}

impl Timeline {
    pub(crate) fn carry_search(&mut self, former: &mut Self) {
        self.search = std::mem::take(&mut former.search);
    }
}

pub(crate) fn observe(s: &mut State, event: &Event) {
    if matches!(event, Event::HistoryInvalidated | Event::SessionDeleted)
        && let Some(backend) = s.transcript_display.timeline.backend.clone()
    {
        crate::workspace::outlines::invalidate(s, &backend);
    }
    let mutation = match event {
        Event::Connected(backend) => s.saved_outlines.mutation(backend),
        _ => None,
    };
    let detached = s.history_detached;
    let has_messages = !s.messages.is_empty();
    let t = owner(s);
    match event {
        Event::Connected(backend) => {
            let same = t.backend.as_ref().is_some_and(|old| {
                old.client_id == backend.client_id
                    && old.workspace == backend.workspace
                    && old.session == backend.session
                    && old.session_directory == backend.session_directory
            });
            let had_paging = !same && t.paging.is_some();
            if !same {
                let width = t.width;
                let outline_lane = t.outline_lane.clone();
                // No former backend: the search was carried over to the folder opened again.
                let search = t
                    .backend
                    .as_ref()
                    .is_none_or(|old| old.same_conversation(backend))
                    .then(|| std::mem::take(&mut t.search));
                *t = Timeline::default();
                t.search = search.unwrap_or_default();
                t.width = width;
                t.outline_lane = outline_lane;
                t.changed = has_messages;
            }
            // Renewing input_scope on Connected can invalidate an in-flight threshold_probe
            // layout callback; bumping width_probe guarantees a fresh probe key if width is unset.
            t.width_probe = WidthProbe::default();
            if t.mutation.is_none() {
                t.mutation = mutation.map(|clock| {
                    let seen = clock.get();
                    (clock, seen)
                });
            }
            t.backend = Some(backend.clone());
            t.refresh = true;
            if !same {
                // Results of the former connection are read again.
                search::rebound(s);
                if had_paging {
                    s.paging = false;
                }
                if let Some(reader) = &mut s.reader {
                    reader.release_pending_anchor();
                }
                if s.transcript_display
                    .search_highlight
                    .as_ref()
                    .is_some_and(|hit| !hit.restore_pending)
                {
                    s.transcript_display.search_highlight = None;
                }
                let reading = s.transcript_display.reading_mut();
                reading.cancel_user_lookup();
                reading.clear_jump_in_flight();
                reading.discard_passage();
            }
        }
        Event::HistoryInvalidated | Event::SessionDeleted | Event::RevertChanged => {
            invalidate_outline(s);
        }
        Event::Workspace(codenomad_client::transport::WorkspaceEvent::SessionMoved { .. }) => {
            invalidate_outline(s);
            owner(s).online = false;
        }
        Event::ConnectionLost
        | Event::Reconnecting
        | Event::AuthenticationRequired(_)
        | Event::WorkspaceMissing => {
            go_offline(s);
        }
        Event::AgentHint(true) if detached => {
            t.refresh |= !t.online;
            t.online = true;
        }
        Event::GuardedReaderSync { page, fence, .. } if fence.is_current() => {
            t.refresh |= !t.online;
            t.online = true;
            t.changed = true;
            t.refresh |= t.running && !page.running;
            t.running = page.running;
        }
        Event::ReaderSync { .. } | Event::Sync(_) => {
            t.refresh |= !t.online;
            t.online = true;
            t.changed = true;
        }
        Event::Older(_) | Event::Message(_) | Event::History(_) => t.changed = true,
        Event::Text(_, event) if event.is_end() => t.changed = true,
        Event::ObservedRunning { running, .. } => {
            t.refresh |= t.running && !running;
            t.running = *running;
        }
        Event::Done => t.refresh = true,
        _ => {}
    }
}

pub(crate) fn conversation_shown(s: &State) -> bool {
    !s.screen.is_launcher()
        && s.pending_selection().is_none()
        && !crate::preview::has_active_preview(s)
        && !crate::files::has_preview(s)
        && !crate::git::has_preview(s)
        && !crate::workspace::mission_has_reader(s)
}

pub(crate) fn rail_pageable(s: &State) -> bool {
    let t = &s.transcript_display.timeline;
    t.rail_shown && t.scroll.get().at.max[1] > 0.5
}

pub(crate) fn rebind_state(s: &State) -> RebindState {
    let t = &s.transcript_display.timeline;
    RebindState { width: t.width }
}

pub(crate) fn restore_rebind_state(s: &mut State, saved: RebindState) {
    let t = owner(s);
    if saved.width.is_finite() && saved.width > 0.0 {
        t.width = saved.width;
    }
}

pub(crate) fn bump_width_probe(s: &mut State) {
    owner(s).width_probe = WidthProbe::default();
    (s.wake)();
}

pub(crate) fn uses_scroll_corner(s: &State) -> bool {
    let t = &s.transcript_display.timeline;
    crate::settings::scroll_controls_in_timeline_corner(s)
        && demanded(s)
        && (t.has_raw_markers || !t.markers.is_empty())
}

pub(crate) fn demanded(s: &State) -> bool {
    let t = &s.transcript_display.timeline;
    conversation_shown(s)
        && crate::settings::show_timeline(s)
        && rune_theme_codenomad::timeline::fits(t.width)
}

pub(crate) fn suspend_for_selection(s: &mut State) {
    let timeline = owner(s);
    timeline.selection_suspended = true;
    cancel_scan(timeline);
}

pub(crate) fn resume_after_selection(s: &mut State) {
    let timeline = owner(s);
    timeline.refresh |= std::mem::take(&mut timeline.selection_suspended);
}

pub(crate) fn rail_layout_pending(s: &State, history_w: f32) -> bool {
    if !history_w.is_finite() || history_w <= 0.0 || !conversation_shown(s) {
        return false;
    }
    let t = &s.transcript_display.timeline;
    let enabled = crate::settings::show_timeline(s);
    let container_w = if t.width.is_finite() && t.width > 0.0 {
        t.width
    } else {
        history_w
    };
    let rail_should_mount = enabled
        && rune_theme_codenomad::timeline::fits(container_w)
        && (t.has_raw_markers || !t.markers.is_empty());
    if enabled
        && rune_theme_codenomad::timeline::fits(history_w)
        && (!rune_theme_codenomad::timeline::fits(t.width)
            || (!rail_should_mount && (!t.visible || t.changed) && !s.messages.is_empty()))
    {
        return true;
    }
    let rail_painted = t.rail_shown && t.rail_bounds.0.get()[2] > 1.0;
    if rail_should_mount && !rail_painted && history_w >= container_w - 1.0 {
        return true;
    }
    !rail_should_mount && t.width.is_finite() && t.width > 0.0 && history_w < t.width - 1.0
}
