//! The visible conversation owns structure and selection; the reader owns bodies.
#[cfg(test)]
mod filter_jump_tests;
mod filters;
mod navigation;
mod preview;
mod reading_line;
pub(crate) mod search;
#[cfg(test)]
pub(crate) mod tests;
mod view;
#[cfg(test)]
mod visual_tests;
pub(crate) use navigation::{
    admit, cancel_jump, failed, input_precedes_admission, poll_reveal, restore_locked_marker,
    restore_search,
};
pub(crate) use preview::{ExcerptCache, window_layout as preview_window_layout};
pub(crate) use preview::{dismiss as dismiss_preview, overlay as preview_overlay};
pub(crate) use reading_line::watch as watch_block;
#[cfg(test)]
pub(crate) use view::first_disabled;
pub(crate) use view::{
    notice_key, observe_history_scroll, observe_history_wheel, poll_edge, transcript_area,
    wrap_session_with_rail,
};

use crate::{State, backend::Backend, platform, transport::Event};
use codenomad_client::{
    Receiver, Sender, bounded,
    timeline::{
        self, MarkerKind, Outline, OutlineIdentityChanged, OutlineRevision, Resident,
        WindowPosition,
    },
};
use std::{
    cell::Cell,
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

#[derive(Clone, PartialEq, Eq)]
struct Marker {
    id: String,
    message: String,
    kind: MarkerKind,
    ordinal: u64,
    continued: bool,
    omitted_before: bool,
    tool: Option<String>,
    pending: bool,
}

impl From<timeline::Marker<'_>> for Marker {
    fn from(m: timeline::Marker<'_>) -> Self {
        Self {
            id: format!("{}:{:?}:{}:{}", m.message, m.kind, m.ordinal, m.continued),
            message: m.message.into(),
            kind: m.kind,
            ordinal: m.ordinal,
            continued: m.continued,
            omitted_before: m.omitted_before,
            tool: m.tool_name.map(str::to_owned),
            pending: false,
        }
    }
}

enum ScanUpdate {
    Seed(Option<Arc<Outline>>),
    Complete(crate::history::Result<Outline>),
}
type Scan = (
    Sender<()>,
    Receiver<ScanUpdate>,
    codenomad_client::backend::HistoryFence,
);

struct RailBounds(rune_theme_codenomad::layout::DrawnRect);

impl Default for RailBounds {
    fn default() -> Self {
        Self(rune_theme_codenomad::layout::DrawnRect::new([0.0; 4]))
    }
}

static NEXT_WIDTH_PROBE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_width_probe() -> u64 {
    NEXT_WIDTH_PROBE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

struct WidthProbe(u64);

impl Default for WidthProbe {
    fn default() -> Self {
        Self(next_width_probe())
    }
}

#[derive(Clone)]
struct OutlineLane(Arc<async_lock::Semaphore>);

impl Default for OutlineLane {
    fn default() -> Self {
        Self(Arc::new(async_lock::Semaphore::new(1)))
    }
}

pub(crate) struct RebindState {
    width: f32,
}

#[derive(Default)]
pub(crate) struct Timeline {
    backend: Option<Backend>,
    outline: Option<Arc<Outline>>,
    mutation: Option<(Rc<Cell<u64>>, u64)>,
    cold_only: bool,
    scan: Option<Scan>,
    selection_suspended: bool,
    outline_lane: OutlineLane,
    revision: Arc<OutlineRevision>,
    refresh: bool,
    changed: bool,
    index_changed: bool,
    online: bool,
    running: bool,
    visible: bool,
    rail_shown: bool,
    poll_input_waiting: bool,
    keep_passage_deferred: Option<(String, f32)>,
    live: bool,
    width: f32,
    width_probe: WidthProbe,
    markers: Vec<Marker>,
    folded: HashMap<String, String>,
    folded_tools: HashMap<String, String>,
    filters_changed: bool,
    filter_revision: u64,
    has_raw_markers: bool,
    pending: BTreeSet<crate::agent_api::ToolSource>,
    version: u64,
    outline_error: bool,
    projection_error: bool,
    jump: navigation::Navigation,
    scroll: Rc<Cell<view::Scroll>>,
    scroll_edges: (bool, bool, bool),
    scroll_seen_messages: usize,
    rail_bounds: RailBounds,
    resident: Vec<(String, Vec<Marker>)>,
    detached: bool,
    pub(crate) paging: Option<(Sender<()>, crate::transport::HistoryEdge)>,
    pub(crate) page_retry: Option<crate::transport::HistoryEdge>,
    reading_line: reading_line::Blocks,
    previews: preview::Previews,
    search: search::Search,
}

impl Timeline {
    pub(crate) fn excerpt_scope(&self) -> Option<u64> {
        self.previews.cache_scope()
    }

    /// Resolves the hovered/focused marker ID to the message ID key used by `ExcerptCache`.
    pub(crate) fn excerpt_target_message(&self) -> Option<&str> {
        let marker_id = self.previews.active_target()?;
        self.markers
            .iter()
            .find(|marker| marker.id == marker_id)
            .map(|marker| marker.message.as_str())
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_excerpt_scope(
        &mut self,
        scope: u64,
        target: Option<(String, String)>,
    ) {
        let marker_id = target.map(|(marker_id, message_id)| {
            self.markers.push(Marker {
                id: marker_id.clone(),
                message: message_id,
                kind: MarkerKind::Assistant,
                ordinal: 0,
                continued: false,
                omitted_before: false,
                tool: None,
                pending: false,
            });
            marker_id
        });
        self.previews.fixture_set_scope(scope, marker_id);
    }

    pub(crate) fn current_outline(&self) -> Option<&Arc<Outline>> {
        (!self.refresh && self.scan.is_none())
            .then_some(self.outline.as_ref())
            .flatten()
    }

    pub(crate) fn outline_revision(&self) -> Arc<OutlineRevision> {
        Arc::clone(&self.revision)
    }

    pub(crate) fn outline_ptr(&self) -> Option<usize> {
        self.outline
            .as_ref()
            .map(|outline| Arc::as_ptr(outline) as usize)
    }

    pub(crate) fn outline_retained_bytes(
        &self,
        seen_outlines: &mut std::collections::HashSet<usize>,
    ) -> usize {
        self.outline.as_ref().map_or(0, |outline| {
            if seen_outlines.insert(Arc::as_ptr(outline) as usize) {
                outline_weight(outline)
            } else {
                0
            }
        })
    }

    pub(crate) fn evictable_outline_bytes(&self, active_outline_ptr: Option<usize>) -> usize {
        self.outline.as_ref().map_or(0, |outline| {
            let ptr = Arc::as_ptr(outline) as usize;
            if active_outline_ptr == Some(ptr) {
                0
            } else {
                outline_weight(outline)
            }
        })
    }

    pub(crate) fn evict_inactive_outline(&mut self) {
        if self.outline.is_none() && self.markers.is_empty() && self.resident.is_empty() {
            return;
        }
        self.outline = None;
        self.markers.clear();
        self.folded.clear();
        self.folded_tools.clear();
        self.has_raw_markers = false;
        self.resident.clear();
        self.refresh = true;
        self.version = self.version.wrapping_add(1);
        self.changed = true;
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_backend(&mut self, backend: Option<Backend>) {
        self.backend = backend;
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_outline(&mut self, outline: Arc<Outline>) {
        self.outline = Some(outline);
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_refresh(&mut self, refresh: bool) {
        self.refresh = refresh;
    }

    #[cfg(test)]
    pub(crate) fn has_outline(&self) -> bool {
        self.outline.is_some()
    }
}

#[cfg(test)]
impl Timeline {
    pub(crate) fn is_online(&self) -> bool {
        self.online
    }
}

pub(crate) fn outline_weight(outline: &Outline) -> usize {
    outline.saved_weight().unwrap_or_else(|| {
        outline.entries.iter().fold(0usize, |total, entry| {
            total
                .saturating_add(size_of::<codenomad_client::timeline::Entry>())
                .saturating_add(entry.id.len())
                .saturating_add(entry.layout.as_ref().map_or(0, String::len))
                .saturating_add(entry.tool_name.as_ref().map_or(0, String::len))
        })
    })
}

fn owner(s: &mut State) -> &mut Timeline {
    &mut s.transcript_display.timeline
}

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
    (s.wake)();
}

fn cancel_scan(t: &mut Timeline) {
    t.revision.invalidate();
    t.scan = None;
}

fn revoke_outline(t: &mut Timeline) {
    t.outline = None;
    t.markers.clear();
    t.folded.clear();
    t.folded_tools.clear();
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

fn drop_uncacheable_outline(t: &mut Timeline) -> bool {
    // A departed view can retain only a cache-sized completed index.
    if t.outline.as_ref().is_some_and(|index| !index.cacheable) {
        t.outline = None;
        t.markers = Vec::new();
        t.folded = HashMap::new();
        t.folded_tools = HashMap::new();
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

fn suspend_view(s: &mut State, keep_outline: bool) {
    if !keep_outline {
        search::close(s);
    }
    cancel_jump(s);
    navigation::clear_browse(s);
    let t = owner(s);
    t.visible = false;
    t.live = false;
    t.rail_bounds.0.set([0.0; 4]);
    t.keep_passage_deferred = None;
    t.previews.hide();
    cancel_scan(t);
    t.refresh = true;
    if !keep_outline {
        drop_uncacheable_outline(t);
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
            if !same {
                let width = t.width;
                let outline_lane = t.outline_lane.clone();
                *t = Timeline::default();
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
            cancel_scan(t);
            t.previews = Default::default();
            t.online = false;
            t.refresh = true;
            cancel_jump(s);
            search::invalidate(s);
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

fn project_root(s: &State) -> Option<&str> {
    Some(s.screen.launcher()?.project.as_ref()?.path.as_str())
}

pub(crate) fn conversation_shown(s: &State) -> bool {
    !s.screen.is_launcher()
        && !crate::preview::has_active_preview(s)
        && !crate::files::has_preview(s)
        && !crate::git::has_preview(s)
        && !crate::workspace::mission_has_reader(s)
}

#[cfg(test)]
#[test]
fn web_preview_yields_the_timeline_column_until_closed() {
    let mut state = crate::init();
    state.phase = crate::Phase::Ready;
    let timeline = owner(&mut state);
    timeline.width = 1200.0;
    timeline.live = true;
    timeline.outline = Some(Arc::new(Outline {
        entries: vec![codenomad_client::timeline::Entry {
            id: "older-message".into(),
            seq: 1,
            kind: codenomad_client::timeline::Kind::User,
            tools: 0,
            reasoning: 0,
            text: Some(1),
            tool_name: None,
            layout: None,
            omitted: None,
        }],
        total: 1,
        cacheable: false,
        saved: None,
    }));
    timeline.index_changed = true;
    assert!(reproject(&mut state));
    let mut rt = rune::Runtime::new(
        state,
        crate::shell::render::view,
        (1200.0, 800.0),
        rune::Env::new(true, 1.0),
    );

    rt.frame(0.0);
    assert!(rt.find("timeline-rail-column").is_some());
    rt.update(crate::preview::toggle_active_session);
    rt.update(|s, tx| {
        poll(s, tx);
    });
    rt.frame(0.01);
    assert!(rt.find("web-preview-viewport").is_some());
    assert!(rt.find("timeline-rail-column").is_none());
    assert!(rt.find("session-composer").is_some());
    assert!(rt.state.transcript_display.timeline.has_outline());

    let (x, y) = rt.find("web-preview-close").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.find("web-preview-viewport").is_none());
    assert!(rt.find("timeline-rail-column").is_some());
}

pub(crate) fn rail_pageable(s: &State) -> bool {
    let t = &s.transcript_display.timeline;
    t.rail_shown && t.scroll.get().at.max[1] > 0.5
}

pub(super) fn apply_width(s: &mut State, width: f32, tx: &mut rune::Tx) -> bool {
    if !width.is_finite() || width <= 0.0 {
        return false;
    }
    let t = owner(s);
    if t.width == width {
        return false;
    }
    let was_shown = t.rail_shown;
    t.width = width;
    let shown = demanded(s) && (owner(s).has_raw_markers || !owner(s).markers.is_empty());
    if !shown {
        owner(s).rail_bounds.0.set([0.0; 4]);
    }
    if shown != was_shown {
        owner(s).rail_shown = shown;
        if owner(s).jump.align.is_none() {
            if owner(s).poll_input_waiting
                || tx.input_waiting()
                || owner(s).scroll.get().wheel_last_rail == Some(false)
            {
                defer_keep_passage(s, tx);
            } else {
                tx.instant();
                crate::chat::reading::keep_passage(s, tx);
            }
        }
    }
    (s.wake)();
    true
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

pub(super) fn bump_width_probe(s: &mut State) {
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

fn reproject(s: &mut State) -> bool {
    let t = &s.transcript_display.timeline;
    let groups = crate::chat::Groups::project(s);
    let tools = groups.collapsed_tools(s);
    let mut heads = HashMap::<_, String>::new();
    let mut folded_tools = HashMap::new();
    let blocks: Vec<_> = s
        .messages
        .iter()
        .map(|r| {
            crate::chat::anchors::blocks(r, crate::chat::anchors::steps(s, &r.id), false)
                .into_iter()
                .filter_map(|b| {
                    if b.marker.kind == MarkerKind::Tool
                        && let Some(&group) = tools.get(b.key.as_str())
                    {
                        let id = Marker::from(b.marker).id;
                        if let Some(head) = heads.get(group) {
                            folded_tools.insert(id, head.clone());
                            return None;
                        }
                        heads.insert(group, id);
                    }
                    Some(b.marker)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let owned: Vec<_> = s
        .messages
        .iter()
        .zip(&blocks)
        .map(|(row, markers)| {
            (
                row.id.clone(),
                markers.iter().copied().map(Marker::from).collect(),
            )
        })
        .collect();
    let rows: Vec<_> = s
        .messages
        .iter()
        .zip(&blocks)
        .map(|(row, markers)| Resident {
            message: &row.id,
            markers,
        })
        .collect();
    if !t.index_changed
        && !t.filters_changed
        && owned == t.resident
        && folded_tools == t.folded_tools
        && t.detached == s.history_detached
    {
        return false;
    }
    let index = t
        .outline
        .as_ref()
        .map_or(&[][..], |outline| outline.entries.as_slice());
    let position = if s.history_detached {
        WindowPosition::Historical
    } else {
        WindowPosition::Latest
    };
    let filter = |markers: Vec<timeline::Marker<'_>>| {
        let has_raw = !markers.is_empty();
        let (markers, folded) = filters::project(s, markers);
        (has_raw, markers, folded)
    };
    let projected = timeline::project(index, &rows, position).map(filter);
    let fallback = if !index.is_empty()
        && matches!(&projected, Err(e) if !e.is::<timeline::UnplacedWindow>())
    {
        timeline::project(&[], &rows, position).ok().map(filter)
    } else {
        None
    };
    let detached = s.history_detached;
    let t = owner(s);
    let new_index = std::mem::take(&mut t.index_changed);
    t.filters_changed = false;
    t.detached = detached;
    t.resident = owned;
    let tools_changed = t.folded_tools != folded_tools;
    match projected {
        Ok((has_raw, markers, folded)) => {
            let mut changed = std::mem::take(&mut t.projection_error);
            if tools_changed
                || has_raw != t.has_raw_markers
                || markers != t.markers
                || folded != t.folded
            {
                t.folded_tools = folded_tools;
                t.has_raw_markers = has_raw;
                t.markers = markers;
                t.folded = folded;
                t.version = t.version.wrapping_add(1);
                filters::reselect(s);
                changed = true;
            }
            changed
        }
        Err(e) if e.is::<timeline::UnplacedWindow>() => {
            let changed = !t.projection_error;
            t.projection_error = true;
            t.refresh |= !new_index;
            changed
        }
        Err(_) => {
            let mut changed = !t.projection_error;
            t.projection_error = true;
            if let Some((has_raw, markers, folded)) = fallback
                && (tools_changed
                    || has_raw != t.has_raw_markers
                    || markers != t.markers
                    || folded != t.folded)
            {
                t.folded_tools = folded_tools;
                t.has_raw_markers = has_raw;
                t.markers = markers;
                t.folded = folded;
                t.version = t.version.wrapping_add(1);
                filters::reselect(s);
                changed = true;
            }
            changed
        }
    }
}

pub(super) fn defer_keep_passage(s: &mut State, tx: &mut rune::Tx) {
    if s.reader
        .as_ref()
        .is_some_and(crate::chat::reader::Reader::defers_scroll)
    {
        return;
    }
    if owner(s).keep_passage_deferred.is_none()
        && let Some(target) = crate::chat::reading::passage_target(s)
    {
        owner(s).keep_passage_deferred = Some(target);
    }
    if owner(s).keep_passage_deferred.is_some() {
        tx.wake_after(std::time::Duration::ZERO);
    }
}

fn flush_deferred_keep_passage(s: &mut State, tx: &mut rune::Tx, input_waiting: bool) -> bool {
    let on_conversation = conversation_shown(s);
    let deferring = s
        .reader
        .as_ref()
        .is_some_and(crate::chat::reader::Reader::defers_scroll);
    let t = owner(s);
    if t.keep_passage_deferred.is_none() {
        return false;
    }
    let scroll = t.scroll.get();
    let scrolled =
        scroll.transcript != t.jump.last.transcript || scroll.wheel_last_rail == Some(false);
    if deferring || scrolled || !on_conversation || t.jump.align.is_some() {
        t.keep_passage_deferred = None;
        return false;
    }
    if input_waiting {
        tx.wake_after(std::time::Duration::ZERO);
        return false;
    }
    if let Some((key, offset)) = t.keep_passage_deferred.take() {
        s.transcript_display
            .reading_mut()
            .note_programmatic_scroll();
        tx.scroll_key_to(key, offset);
        true
    } else {
        false
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut rune::Tx) -> bool {
    let input_waiting = tx.input_waiting();
    owner(s).poll_input_waiting = input_waiting;
    let mut changed = sync_outline_mutation(s) | flush_deferred_keep_passage(s, tx, input_waiting);
    if !demanded(s) {
        let on_conversation = conversation_shown(s);
        owner(s).previews.hide();
        let was_visible = std::mem::take(&mut owner(s).visible);
        let was_shown = std::mem::take(&mut owner(s).rail_shown);
        owner(s).rail_bounds.0.set([0.0; 4]);
        if was_visible {
            navigation::clear_browse(s);
        }
        if !on_conversation {
            let web_preview = crate::preview::is_showing_for_active_session(s);
            if std::mem::take(&mut owner(s).live)
                || was_visible
                || (!web_preview && search::is_open(s))
                || navigation::has_pending_or_locked(s)
            {
                // A session preview covers the transcript without leaving the current view.
                suspend_view(s, web_preview);
                changed = true;
            }
            return changed | navigation::apply_alignment(s, tx);
        }
        if was_shown && owner(s).jump.align.is_none() {
            if input_waiting {
                defer_keep_passage(s, tx);
            } else {
                crate::chat::reading::keep_passage(s, tx);
            }
        }
        if std::mem::take(&mut owner(s).live) || was_visible {
            cancel_scan(owner(s));
            owner(s).refresh = true;
            drop_uncacheable_outline(owner(s));
            changed = true;
        }
        changed |= navigation::cancel_rail_jump(s, !crate::settings::show_timeline(s));
        return changed | navigation::poll(s, tx);
    }
    let wake = s.wake.clone();
    let pending = filters::pending(s);
    let filter_revision = s.rail_filter_revision;
    let project = project_root(s).map(str::to_owned);
    let t = owner(s);
    if t.pending != pending || t.filter_revision != filter_revision {
        t.pending = pending;
        t.filter_revision = filter_revision;
        t.filters_changed = true;
        t.changed = true;
    }
    t.visible = true;
    t.live = true;
    let mut remember = None;
    if t.scan
        .as_ref()
        .is_some_and(|(_, _, fence)| !fence.is_current())
    {
        cancel_scan(t);
        t.refresh = true;
    }
    while let Some(update) = t.scan.as_ref().and_then(|(_, in_, _)| in_.try_recv().ok()) {
        changed = true;
        match update {
            ScanUpdate::Seed(Some(seed)) if t.outline.is_none() => {
                t.outline = Some(seed);
                t.changed = true;
                t.index_changed = true;
            }
            ScanUpdate::Seed(None) => revoke_outline(t),
            ScanUpdate::Seed(Some(_)) => {}
            ScanUpdate::Complete(result) => {
                t.scan = None;
                t.outline_error = result.is_err();
                match result {
                    Ok(index) => {
                        if t.outline
                            .as_ref()
                            .is_none_or(|old| old.entries != index.entries)
                        {
                            t.changed = true;
                            t.index_changed = true;
                        }
                        let index = Arc::new(index);
                        remember = Some(index.clone());
                        t.outline = Some(index);
                        t.cold_only = false;
                    }
                    Err(error) if error.is::<OutlineIdentityChanged>() => revoke_outline(t),
                    Err(_) => {}
                }
            }
        }
    }
    if let Some(index) = remember {
        crate::workspace::outlines::remember(s, index);
    }
    let restoring_cache = s.saved_outlines.is_loading();
    let first_frame_drawn = !crate::shell::panel_reads_deferred(s);
    let t = owner(s);
    if t.online
        && first_frame_drawn
        && !t.selection_suspended
        && t.refresh
        && t.scan.is_none()
        && (!restoring_cache || t.cold_only || t.outline.is_some())
        && let Some((backend, fence)) = t.backend.as_ref().and_then(|backend| {
            let fence = backend.history_fence();
            fence.is_current().then(|| (backend.clone(), fence))
        })
    {
        t.refresh = false;
        let revision = t.revision.clone();
        let (cancel, cancelled) = bounded(1);
        let prior = t.outline.clone();
        let (out, in_) = bounded(2);
        t.scan = Some((cancel, in_, fence));
        let outline_lane = t.outline_lane.0.clone();
        let seed = (!t.cold_only)
            .then_some(project.as_deref())
            .flatten()
            .and_then(|root| {
                prior
                    .filter(|o| o.saved_for(&backend, root))
                    .or_else(|| crate::workspace::outlines::seed(s, &backend, root))
            });
        platform::spawn(async move {
            // Dedicated 1-permit lane: active outline scans never starve behind background
            // inventory sweeps and never block file/diff preview reads.
            let Some(_permit) =
                platform::reads::cancellable(&cancelled, outline_lane.acquire_arc()).await
            else {
                return;
            };
            let read = backend.read_outline_cached(&revision, project.as_deref(), seed, |index| {
                if out.try_send(ScanUpdate::Seed(index)).is_ok() {
                    wake();
                }
            });
            if let Some(result) = platform::reads::cancellable(&cancelled, read).await
                && out.send(ScanUpdate::Complete(result)).await.is_ok()
            {
                wake();
            }
        });
    }
    let t = owner(s);
    if std::mem::take(&mut t.changed) || (t.resident.is_empty() && !s.messages.is_empty()) {
        changed |= reproject(s);
    }
    let shown = owner(s).has_raw_markers || !owner(s).markers.is_empty();
    if !shown {
        owner(s).rail_bounds.0.set([0.0; 4]);
    }
    let was_shown = std::mem::replace(&mut owner(s).rail_shown, shown);
    if shown != was_shown {
        changed = true;
        if owner(s).jump.align.is_none() {
            if input_waiting {
                defer_keep_passage(s, tx);
            } else {
                crate::chat::reading::keep_passage(s, tx);
            }
        }
    }
    changed | navigation::poll(s, tx) | preview::poll(s, tx)
}
