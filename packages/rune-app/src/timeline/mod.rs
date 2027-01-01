//! The visible conversation owns structure and selection; the reader owns bodies.
mod backfill;
#[cfg(test)]
mod filter_jump_tests;
mod filters;
mod lifecycle;
mod navigation;
mod poll;
mod preview;
mod projection;
mod rail;
mod reading_line;
mod reflow;
pub(crate) mod search;
pub(crate) mod search_hit;
#[cfg(test)]
pub(crate) mod tests;
mod view;
pub(crate) use backfill::{MAX_BACKFILL_PAGES, OlderBackfill};
pub(crate) use filters::{context_visible, inferred_websearch, reasoning_visible};
pub(super) use lifecycle::bump_width_probe;
pub(crate) use lifecycle::{
    conversation_shown, demanded, filters_changed, first_window_visible, go_offline, observe,
    rail_layout_pending, rail_pageable, rebind_state, restore_rebind_state, resume_after_selection,
    structure_changed, suspend, suspend_for_selection, sync_outline_mutation, uses_scroll_corner,
};
pub(crate) use navigation::{
    admit, cancel_jump, failed, input_precedes_admission, poll_reveal, restore_locked_marker,
    restore_search,
};
pub(crate) use poll::poll;
pub(crate) use preview::{ExcerptCache, window_layout as preview_window_layout};
pub(crate) use preview::{dismiss as dismiss_preview, overlay as preview_overlay};
pub(in crate::timeline) use projection::reproject;
pub(crate) use rail::sync_rail_filters;
pub(crate) use reading_line::watch as watch_block;
pub(in crate::timeline) use reflow::apply_width;
#[cfg(test)]
pub(in crate::timeline) use reflow::defer_keep_passage;
#[cfg(test)]
pub(crate) use view::first_disabled;
pub(crate) use view::{
    announce_paging, history_unreadable, notice_key, observe_history_scroll, observe_history_wheel,
    poll_edge, transcript_area, wrap_session_with_rail,
};

use crate::{State, backend::Backend};
use codenomad_client::{
    Receiver, Sender,
    timeline::{self, MarkerKind, Outline, OutlineRevision},
};
use std::{
    cell::Cell,
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

pub(crate) enum ToolPreview {
    Subagent {
        agent: Option<String>,
        prompt: String,
        output: String,
    },
    Tool {
        icon_name: String,
        name: String,
        detail: Option<String>,
        files: Vec<String>,
        body: String,
        fenced_lang: Option<&'static str>,
    },
}

pub(crate) struct Block<'a> {
    pub marker: timeline::Marker<'a>,
    pub key: String,
    pub reveal: usize,
    pub text: &'a str,
    pub part: Option<usize>,
}

#[derive(Clone, Copy)]
pub(crate) struct ChatHooks {
    pub(crate) request_page: fn(&mut State, crate::transport::HistoryEdge) -> bool,
    pub(crate) oldest: fn(&mut State, &mut rune::Tx) -> bool,
    pub(crate) install_anchor: fn(&mut State, crate::history::Page),
    pub(crate) handle_forwarded_history_wheel:
        fn(&mut State, &rune::WheelEvent, &mut rune::Tx) -> bool,
}

pub(super) fn request_page(s: &mut State, edge: crate::transport::HistoryEdge) -> bool {
    let f = s.transcript_display.timeline_hooks.get().request_page;
    f(s, edge)
}

pub(super) fn oldest(s: &mut State, tx: &mut rune::Tx) -> bool {
    let f = s.transcript_display.timeline_hooks.get().oldest;
    f(s, tx)
}

pub(super) fn install_anchor(s: &mut State, page: crate::history::Page) {
    let f = s.transcript_display.timeline_hooks.get().install_anchor;
    f(s, page);
}

pub(super) fn handle_forwarded_history_wheel(
    s: &mut State,
    event: &rune::WheelEvent,
    tx: &mut rune::Tx,
) -> bool {
    let f = s
        .transcript_display
        .timeline_hooks
        .get()
        .handle_forwarded_history_wheel;
    f(s, event, tx)
}

pub(crate) fn cancel_page(s: &mut State) {
    let timeline = &mut s.transcript_display.timeline;
    timeline.page_retry = None;
    if timeline.paging.take().is_some() {
        s.paging = false;
    }
}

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
    live: bool,
    width: f32,
    width_probe: WidthProbe,
    markers: Vec<Marker>,
    folded: HashMap<String, String>,
    folded_tools: HashMap<String, (String, &'static str)>,
    rail: rail::Rail,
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
    pub(crate) backfill: OlderBackfill,
    reading_line: reading_line::Blocks,
    previews: preview::Previews,
    search: search::Search,
}

impl Timeline {
    pub(crate) fn mark_structure_changed(&mut self) {
        self.changed = true;
    }

    pub(crate) fn history_viewport_scroll(&self) -> rune_theme_codenomad::timeline::ScrollPosition {
        self.scroll.get().viewport
    }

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
        self.rail.reset_kept();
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
    outline.weight()
}

fn owner(s: &mut State) -> &mut Timeline {
    &mut s.transcript_display.timeline
}
