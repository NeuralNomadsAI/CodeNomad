mod labels;
mod preview;
#[cfg(test)]
mod tests;
mod view;
#[cfg(test)]
mod visual_tests;
pub(crate) use view::{HOST, overlay, toggle, trigger};

use crate::{
    State,
    chat::search_hit::Landing,
    history::{Result, Row},
    platform,
};
use codenomad_client::{
    Receiver, Sender, bounded,
    search::{MIN_QUERY_UNITS, Page, Ranked},
};
use rune::{Key, KeyEvent, Tx, edit::TextEdit};

const DEBOUNCE: f64 = 0.250;
const FIELD: &str = "history-search-query";
const FOCUS: &str = "history-search-query/value/input";
type Destination = (
    crate::backend::Backend,
    String,
    String,
    crate::chat::search_hit::SearchHit,
    Row,
);

struct Flight {
    _cancel: Sender<()>,
    progress: std::sync::Arc<std::sync::Mutex<Option<Page>>>,
    complete: Receiver<Result<Ranked>>,
}

struct Frame(rune_theme_codenomad::layout::DrawnRect);

impl Default for Frame {
    fn default() -> Self {
        Self(rune_theme_codenomad::layout::DrawnRect::new([0.; 4]))
    }
}

#[derive(Clone, Default)]
struct BodyScroll(
    std::rc::Rc<std::cell::Cell<(rune_theme_codenomad::timeline::ScrollPosition, Option<f32>)>>,
);

#[derive(Default)]
struct MarkerIndex {
    key: (u64, usize, usize, usize, usize, Option<usize>, String),
    /// Per message ID: `(all_hits_mask, selected_hit_mask)`.
    /// Bits: 1 = Text, 2 = Tool, 4 = Reasoning, 8 = fallback (any marker of that message).
    entries: std::collections::HashMap<String, (u8, u8)>,
}

#[derive(Default)]
pub(super) struct Search {
    open: bool,
    query: TextEdit,
    text: String,
    ranked: bool,
    scope_open: bool,
    frame: Frame,
    body_frame: Frame,
    body_scroll: BodyScroll,
    results_frame: Frame,
    results_scroll: BodyScroll,
    position: Option<[f32; 2]>,
    drag: Option<([f32; 2], Option<[f32; 2]>)>,
    technical: bool,
    due: Option<f64>,
    cursor: Option<String>,
    results: Option<Ranked>,
    error: bool,
    flight: Option<Flight>,
    selected: Option<usize>,
    auto_placed: Option<(String, String, u64)>,
    destination: Option<(Sender<()>, Receiver<Result<Destination>>)>,
    open_error: bool,
    labels: labels::Labels,
    preview: preview::Preview,
    marker_index: std::cell::RefCell<MarkerIndex>,
}

pub(super) fn covers_point(s: &State, x: f32, y: f32) -> bool {
    if !is_open(s) {
        return false;
    }
    let [rx, ry, rw, rh] = s.transcript_display.timeline.search.frame.0.get();
    rw > 0.0 && rh > 0.0 && x >= rx && x <= rx + rw && y >= ry && y <= ry + rh
}

fn scroll_rect(
    rect: [f32; 4],
    scroll: &BodyScroll,
    key: &'static str,
    x: f32,
    y: f32,
    dy: f32,
    tx: &mut Tx,
) -> bool {
    let [bx, by, bw, bh] = rect;
    let (pos, target) = scroll.0.get();
    if dy != 0.0
        && pos.max[1] > 0.0
        && bw > 0.0
        && bh > 0.0
        && x >= bx
        && x <= bx + bw
        && y >= by
        && y <= by + bh
    {
        let current = target.unwrap_or(pos.offset[1]);
        let next = (current - dy).clamp(0.0, pos.max[1].max(0.0));
        if (next - current).abs() > f32::EPSILON {
            scroll.0.set((pos, Some(next)));
            tx.scroll_to_instant(key, pos.offset[0], next);
            return true;
        }
    }
    false
}

fn clip_rect(inner: [f32; 4], outer: [f32; 4]) -> [f32; 4] {
    let x0 = inner[0].max(outer[0]);
    let y0 = inner[1].max(outer[1]);
    let x1 = (inner[0] + inner[2]).min(outer[0] + outer[2]);
    let y1 = (inner[1] + inner[3]).min(outer[1] + outer[3]);
    if x1 > x0 && y1 > y0 {
        [x0, y0, x1 - x0, y1 - y0]
    } else {
        [0.0; 4]
    }
}

pub(super) fn forward_wheel(s: &State, x: f32, y: f32, dy: f32, tx: &mut Tx) -> bool {
    if !covers_point(s, x, y) {
        return false;
    }
    let model = &s.transcript_display.timeline.search;
    let body = model.body_frame.0.get();
    let results = clip_rect(model.results_frame.0.get(), body);
    if !scroll_rect(results, &model.results_scroll, view::RESULTS, x, y, dy, tx) {
        scroll_rect(body, &model.body_scroll, view::BODY, x, y, dy, tx);
    }
    true
}

const MARK_TEXT: u8 = 1 << 0;
const MARK_TOOL: u8 = 1 << 1;
const MARK_REASONING: u8 = 1 << 2;
const MARK_FALLBACK: u8 = 1 << 3;

fn hit_kind_bit(kind: codenomad_client::search::Kind) -> u8 {
    match kind {
        codenomad_client::search::Kind::Text => MARK_TEXT,
        codenomad_client::search::Kind::Tool => MARK_TOOL,
        codenomad_client::search::Kind::Reasoning => MARK_REASONING,
    }
}

fn marker_kind_bit(kind: codenomad_client::timeline::MarkerKind) -> u8 {
    use codenomad_client::timeline::MarkerKind;
    match kind {
        MarkerKind::Reasoning => MARK_REASONING,
        MarkerKind::Tool => MARK_TOOL,
        MarkerKind::User | MarkerKind::Assistant | MarkerKind::System | MarkerKind::Compaction => {
            MARK_TEXT
        }
    }
}

/// Returns whether `marker` matches the active history search in the current session, and whether
/// it is the currently selected match.
pub(super) fn marker_match(
    s: &State,
    marker: &super::Marker,
) -> rune_theme_codenomad::timeline::SearchMark {
    use rune_theme_codenomad::timeline::SearchMark;

    if !is_open(s) {
        return SearchMark::None;
    }
    let timeline = &s.transcript_display.timeline;
    let Some(session) = timeline.backend.as_ref().map(|b| b.session.as_str()) else {
        return SearchMark::None;
    };
    let model = &timeline.search;
    let Some(page) = model.page() else {
        return SearchMark::None;
    };
    if page.hits.is_empty() {
        return SearchMark::None;
    }
    let key = (
        timeline.version,
        timeline.markers.as_ptr() as usize,
        timeline.markers.len(),
        page.hits.as_ptr() as usize,
        page.hits.len(),
        model.selected,
        session,
    );
    let mut index = model.marker_index.borrow_mut();
    let cache_hit = index.key.0 == key.0
        && index.key.1 == key.1
        && index.key.2 == key.2
        && index.key.3 == key.3
        && index.key.4 == key.4
        && index.key.5 == key.5
        && index.key.6 == key.6;
    if !cache_hit {
        index.entries.clear();
        for (i, hit) in page.hits.iter().enumerate() {
            if hit.session != session {
                continue;
            }
            let bit = hit_kind_bit(hit.kind);
            let entry = index.entries.entry(hit.message.clone()).or_insert((0, 0));
            entry.0 |= bit;
            if model.selected == Some(i) {
                entry.1 |= bit;
            }
        }
        if !index.entries.is_empty() {
            let mut present: std::collections::HashMap<&str, u8> =
                std::collections::HashMap::with_capacity(index.entries.len());
            for m in &timeline.markers {
                if index.entries.contains_key(&m.message) {
                    *present.entry(m.message.as_str()).or_insert(0) |= marker_kind_bit(m.kind);
                }
            }
            for (message, (all_mask, selected_mask)) in &mut index.entries {
                let have = present.get(message.as_str()).copied().unwrap_or(0);
                if (*all_mask & !have) != 0 {
                    *all_mask |= MARK_FALLBACK;
                }
                if (*selected_mask & !have) != 0 {
                    *selected_mask |= MARK_FALLBACK;
                }
            }
        }
        index.key = (key.0, key.1, key.2, key.3, key.4, key.5, key.6.to_owned());
    }
    let Some(&(all_mask, selected_mask)) = index.entries.get(&marker.message) else {
        return SearchMark::None;
    };
    let bit = marker_kind_bit(marker.kind) | MARK_FALLBACK;
    if (selected_mask & bit) != 0 {
        SearchMark::Active
    } else if (all_mask & bit) != 0 {
        SearchMark::Match
    } else {
        SearchMark::None
    }
}

/// Lightweight fingerprint of the search state that affects timeline marker highlights so
/// `virtual_rows_version` refreshes visible rail bands whenever matches or selection change.
pub(super) fn marker_version(s: &State) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let open = is_open(s);
    open.hash(&mut h);
    if open {
        let model = &s.transcript_display.timeline.search;
        model.selected.hash(&mut h);
        model.text.hash(&mut h);
        if let Some(page) = model.page() {
            page.hits.len().hash(&mut h);
            for hit in &page.hits {
                hit.session.hash(&mut h);
                hit.message.hash(&mut h);
                (hit.kind as u8).hash(&mut h);
            }
            if let Some(sel) = model.selected.and_then(|i| page.hits.get(i)) {
                sel.session.hash(&mut h);
                sel.message.hash(&mut h);
                sel.part.hash(&mut h);
            }
        }
    }
    h.finish()
}

fn state(s: &mut State) -> &mut Search {
    &mut super::owner(s).search
}

pub(crate) fn available(s: &State) -> bool {
    visible(s)
}

/// Whether the header Search icon is shown: stays visible even while a file, Git diff,
/// or mission summary preview covers the transcript, matching Solid `instance-shell2.tsx`.
pub(crate) fn header_visible(s: &State) -> bool {
    !s.screen.is_launcher() && s.transcript_display.timeline.backend.is_some()
}

fn visible(s: &State) -> bool {
    !s.screen.is_launcher()
        && !crate::files::has_preview(s)
        && !crate::git::has_preview(s)
        && !crate::workspace::mission_has_reader(s)
        && s.transcript_display.timeline.backend.is_some()
}

pub(crate) fn is_open(s: &State) -> bool {
    s.transcript_display.timeline.search.open && visible(s)
}

pub(crate) fn is_composing(s: &State) -> bool {
    is_open(s) && s.transcript_display.timeline.search.query.is_composing()
}

pub(crate) fn overlay_open(s: &State) -> bool {
    is_open(s) && s.transcript_display.timeline.search.scope_open
}

/// Whether "Open conversation" is still resolving its destination.
pub(crate) fn destination_pending(s: &State) -> bool {
    s.transcript_display.timeline.search.destination.is_some()
}

pub(crate) fn cancel_destination(s: &mut State) {
    state(s).destination = None;
}

#[cfg(test)]
pub(crate) fn fixture_scope_open(
    s: &mut State,
    backend: Option<crate::backend::Backend>,
    open: bool,
) {
    let timeline = super::owner(s);
    if backend.is_some() {
        timeline.backend = backend;
    }
    timeline.search.open = open;
    timeline.search.scope_open = open;
}

#[cfg(test)]
pub(crate) fn fixture_blur(s: &mut State) {
    state(s).query.focused = false;
}

#[cfg(test)]
pub(super) fn deliver_result(s: &mut State) {
    let model = state(s);
    model.open = true;
    let (signal, _cancelled) = bounded(1);
    let (out, complete) = bounded(1);
    let _ = out.try_send(Ok(Ranked::Unsupported));
    model.flight = Some(Flight {
        _cancel: signal,
        progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
        complete,
    });
}

#[cfg(test)]
pub(super) fn fixture_hits(s: &mut State, count: usize) {
    let model = state(s);
    model.open = true;
    model.text = "row".into();
    model.query = TextEdit::new("row");
    model.results = Some(Ranked::Ranked {
        version: 1,
        capped: false,
        examined_before: 0,
        exclusions: Vec::new(),
        page: Page {
            hits: (0..count)
                .map(|i| codenomad_client::search::Hit {
                    session: "s".into(),
                    message: format!("row-{i}"),
                    role: "user".into(),
                    part: 0,
                    kind: codenomad_client::search::Kind::Text,
                    excerpt: format!("Long matching row {i} with enough text to overflow results"),
                })
                .collect(),
            cursor: None,
            scanned: count as u64,
            skipped: 0,
        },
    });
}

#[cfg(test)]
pub(super) fn set_position(s: &mut State, pos: [f32; 2]) {
    state(s).position = Some(pos);
}

#[cfg(test)]
pub(super) fn body_scroll_offset(s: &State) -> f32 {
    let search = &s.transcript_display.timeline.search;
    search.body_scroll.0.get().0.offset[1] + search.results_scroll.0.get().0.offset[1]
}

pub(crate) fn close(s: &mut State) {
    clear_selection(s);
    *state(s) = Search::default();
}

pub(crate) fn invalidate(s: &mut State) {
    clear_selection(s);
    let model = state(s);
    if model.open {
        model.reset();
    }
}

fn set_highlight(s: &mut State, next: Option<crate::chat::search_hit::SearchHit>) {
    if next.is_some() || s.transcript_display.search_highlight.is_some() {
        s.revision += 1;
    }
    s.transcript_display.search_highlight = next;
}

fn clear_selection(s: &mut State) {
    super::navigation::cancel_search(s);
    set_highlight(s, None);
}

fn clear_query(s: &mut State, tx: &mut Tx) {
    clear_selection(s);
    let model = state(s);
    model.query = TextEdit::new("");
    model.query.focused = true;
    model.text.clear();
    model.auto_placed = None;
    model.reset();
    model.due = None;
    tx.focus_when_shown(FOCUS, true);
}

fn query_changed(s: &mut State, tx: &mut Tx) {
    let model = state(s);
    if model.query.text.trim() != model.text {
        let was_short = model.short_query();
        model.text = model.query.text.trim().to_owned();
        if !was_short && let Some(hint) = model.minimum_hint() {
            rune_theme_codenomad::timeline::search::announce(tx, hint);
        }
        model.auto_placed = None;
        model.reset();
        let due = tx.clock() + DEBOUNCE;
        model.due = Some(due);
        tx.wake_at(due);
        clear_selection(s);
    }
}

pub(super) fn retry_selected(s: &mut State, tx: &mut Tx) {
    let model = state(s);
    if model.query.text.trim() == model.text
        && let Some(index) = model.selected
    {
        select(s, index, tx);
    }
}

pub(crate) fn close_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape && state(s).open {
        if std::mem::take(&mut state(s).scope_open) {
            return true;
        }
        let target = view::return_focus_key(s);
        close(s);
        tx.focus(target, true);
        return true;
    }
    false
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    if !visible(s) {
        return;
    }
    state(s).open = true;
    state(s).query.focused = true;
    tx.focus_when_shown(FOCUS, true);
}

pub(crate) fn open_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if crate::shell::shortcut_blocked(s, event, tx) {
        return false;
    }
    if state(s).open
        && state(s).query.focused
        && matches!(event.key, Key::Text(_))
        && (!event.mods.alt || event.mods.ctrl)
    {
        return false;
    }
    if crate::settings::match_shortcut(s, event, tx, |matches| {
        matches("session-search").then_some(())
    })
    .is_some()
        && visible(s)
    {
        if !tx.key_repeat() {
            open(s, tx);
        }
        return true;
    }
    false
}

pub(crate) fn keys(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    close_key(s, event, tx) || open_key(s, event, tx)
}

impl Search {
    fn short_query(&self) -> bool {
        !self.text.is_empty() && self.text.encode_utf16().count() < MIN_QUERY_UNITS
    }

    fn is_pending(&self, online: bool) -> bool {
        self.flight.is_some()
            || (online && self.due.is_some() && !self.text.is_empty() && !self.short_query())
    }

    fn minimum_hint(&self) -> Option<String> {
        self.short_query().then(|| {
            rune_theme_codenomad::catalogue::format(
                crate::strings::locale(),
                "messageSection.search.count.minChars",
                &[("count", &MIN_QUERY_UNITS.to_string())],
            )
        })
    }

    fn reset_for_new_search(&mut self) {
        self.auto_placed = None;
        self.reset();
    }
    fn reset(&mut self) {
        self.labels = Default::default();
        self.cursor = None;
        self.run();
    }
    fn run(&mut self) {
        self.flight = None;
        self.results = None;
        self.results_frame.0.set([0.0; 4]);
        self.results_scroll.0.set(Default::default());
        self.labels.update(Vec::new());
        self.preview = Default::default();
        self.selected = None;
        self.destination = None;
        self.open_error = false;
        self.error = false;
        self.marker_index.get_mut().entries.clear();
        self.marker_index.get_mut().key = Default::default();
        self.due = Some(0.0);
    }
    fn page(&self) -> Option<&Page> {
        match self.results.as_ref()? {
            Ranked::Ranked { page, .. } => Some(page),
            _ => None,
        }
    }
}

pub(crate) fn settle_destination(s: &mut State, tx: &mut Tx) -> bool {
    if !is_open(s) {
        return false;
    }
    let model = state(s);
    if tx.input_waiting() && model.destination.is_some() {
        tx.wake_after(std::time::Duration::ZERO);
        return false;
    }
    match model
        .destination
        .as_ref()
        .map(|(_, inbox)| inbox.try_recv())
    {
        Some(Ok(destination)) => {
            state(s).destination = None;
            if let Ok((backend, title, slug, mut hit, row)) = destination
                && crate::launcher::can_change_session(s)
                && !s.screen.launcher().is_some_and(|l| l.pending)
            {
                match hit.landing(s, &[], &row, 0) {
                    Landing::Visible(..) => {
                        close(s);
                        crate::launcher::bind_search(
                            s,
                            backend,
                            title,
                            &slug,
                            hit.message.clone(),
                            tx,
                        );
                        crate::preview::show_chat(s, tx);
                        hit.restore_pending = true;
                        set_highlight(s, Some(hit));
                    }
                    Landing::Filtered => super::navigation::refuse_filtered(s),
                    Landing::Missing => state(s).open_error = true,
                }
            } else {
                state(s).open_error = true;
            }
            return true;
        }
        Some(Err(codenomad_client::TryRecvError::Closed)) => {
            let model = state(s);
            model.destination = None;
            model.open_error = true;
            return true;
        }
        Some(Err(codenomad_client::TryRecvError::Empty)) | None => {}
    }
    false
}

pub(crate) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if !state(s).open {
        return false;
    }
    if !visible(s) {
        close(s);
        return true;
    }
    let timeline = &s.transcript_display.timeline;
    let backend = timeline.backend.clone().filter(|_| timeline.online);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let model = state(s);
    let mut changed = false;
    if let Some(due) = model.due {
        if model.text.encode_utf16().count() < MIN_QUERY_UNITS {
            model.due = None;
        } else if now < due {
            tx.wake_at(due);
        } else if let Some(backend) = backend {
            model.due = None;
            let text = model.text.clone();
            let ranked = model.ranked;
            let technical = model.technical;
            let cursor = model.cursor.clone();
            let (cancel, cancelled) = bounded(1);
            let progress = std::sync::Arc::new(std::sync::Mutex::new(None));
            let progress_tx = progress.clone();
            let (out, complete) = bounded(1);
            model.flight = Some(Flight {
                _cancel: cancel,
                progress,
                complete,
            });
            changed = true;
            platform::spawn(async move {
                let Some(_permit) = reads.background(&cancelled).await else {
                    return;
                };
                let work = async {
                    if ranked {
                        backend
                            .rank_history(&text, technical, cursor.as_deref())
                            .await
                    } else {
                        backend
                            .search_history(&text, technical, cursor.as_deref(), |page| {
                                if let Ok(mut slot) = progress_tx.lock() {
                                    *slot = Some(page.clone());
                                }
                                wake();
                            })
                            .await
                            .map(|page| Ranked::Ranked {
                                version: 1,
                                capped: false,
                                examined_before: 0,
                                exclusions: Vec::new(),
                                page,
                            })
                    }
                };
                if let Some(result) = platform::reads::cancellable(&cancelled, work).await
                    && out.send(result).await.is_ok()
                {
                    wake();
                }
            });
        }
    }
    if let Some(page) = model
        .flight
        .as_ref()
        .and_then(|flight| flight.progress.lock().ok()?.take())
    {
        changed = true;
        model.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page,
        });
    }
    let mut settled = false;
    match model
        .flight
        .as_ref()
        .map(|flight| flight.complete.try_recv())
    {
        Some(Ok(result)) => {
            changed = true;
            model.flight = None;
            match result {
                Ok(result) => {
                    model.results = Some(result);
                    settled = true;
                }
                Err(_) => model.error = true,
            }
        }
        Some(Err(codenomad_client::TryRecvError::Closed)) => {
            changed = true;
            model.flight = None;
            model.error = true;
        }
        Some(Err(codenomad_client::TryRecvError::Empty)) | None => {}
    }
    if settled && model.selected.is_none() {
        auto_select_resident_first(s, tx);
    }
    if changed && state(s).ranked {
        let model = &mut s.transcript_display.timeline.search;
        let ids = model
            .page()
            .into_iter()
            .flat_map(|page| &page.hits)
            .map(|hit| hit.session.clone())
            .collect();
        model.labels.update(ids);
    }
    changed | labels::poll(s) | preview::poll(s)
}

fn auto_select_resident_first(s: &mut State, tx: &mut Tx) {
    if crate::preview::is_showing_for_active_session(s) {
        return;
    }
    let first = {
        let model = &s.transcript_display.timeline.search;
        if model.query.text.trim() != model.text {
            return;
        }
        model.page().and_then(|page| page.hits.first()).cloned()
    };
    let Some(hit) = first else {
        return;
    };
    let placed_key = (hit.session.clone(), hit.message.clone(), hit.part);
    if s.transcript_display.timeline.search.auto_placed.as_ref() == Some(&placed_key) {
        return;
    }
    if !s
        .transcript_display
        .timeline
        .backend
        .as_ref()
        .is_some_and(|b| b.session == hit.session)
    {
        return;
    }
    let candidate = {
        let model = &s.transcript_display.timeline.search;
        crate::chat::search_hit::SearchHit::new(&hit, &model.text, model.ranked)
    };
    let visible = crate::chat::anchors::visible_rows(s);
    let infer = if s.history_detached { &[] } else { visible };
    let Some(row) = visible.iter().find(|row| row.id == hit.message) else {
        return;
    };
    let steps = crate::chat::anchors::steps(s, &row.id);
    if matches!(
        candidate.landing(s, infer, row, steps),
        Landing::Visible(..)
    ) {
        state(s).auto_placed = Some(placed_key);
        select(s, 0, tx);
    }
}

fn move_match(s: &mut State, tx: &mut Tx, next: bool) {
    let model = state(s);
    let count = model.page().map_or(0, |page| page.hits.len());
    if count == 0 {
        if model.due.is_some()
            && model.flight.is_none()
            && !model.text.is_empty()
            && !model.short_query()
        {
            model.due = Some(0.0);
            tx.wake_after(std::time::Duration::ZERO);
        }
        return;
    }
    let index = match model.selected {
        Some(i) if next => (i + 1) % count,
        Some(i) => (i + count - 1) % count,
        None if next => 0,
        None => count - 1,
    };
    select(s, index, tx);
}

fn select(s: &mut State, index: usize, tx: &mut Tx) {
    let model = state(s);
    if model.query.text.trim() != model.text {
        return;
    }
    let hit = model.page().and_then(|page| page.hits.get(index)).cloned();
    if let Some(hit) = hit {
        clear_selection(s);
        let model = state(s);
        model.destination = None;
        model.open_error = false;
        model.selected = Some(index);
        if s.transcript_display
            .timeline
            .backend
            .as_ref()
            .is_some_and(|b| b.session == hit.session)
        {
            crate::preview::show_chat(s, tx);
            let highlight = {
                let model = state(s);
                crate::chat::search_hit::SearchHit::new(&hit, &model.text, model.ranked)
            };
            set_highlight(s, Some(highlight));
            super::navigation::seek_message(s, &hit.message, tx);
            state(s).preview = Default::default();
        } else {
            preview::start(s, hit, tx);
        }
    }
}

fn open_result(s: &mut State, _: &mut Tx) {
    if !crate::launcher::can_change_session(s) || s.screen.launcher().is_some_and(|l| l.pending) {
        return;
    }
    let model = state(s);
    if model.destination.is_some() {
        return;
    }
    let hit = model
        .selected
        .and_then(|i| model.page()?.hits.get(i))
        .cloned();
    let Some(hit) = hit else { return };
    if !crate::chat::anchors::context_visible(s, &hit.role)
        || hit.kind == codenomad_client::search::Kind::Reasoning
            && !crate::chat::anchors::reasoning_visible(s)
    {
        super::navigation::refuse_filtered(s);
        return;
    }
    let target = crate::chat::search_hit::SearchHit::new(&hit, &state(s).text, true);
    let Some(backend) = s.transcript_display.timeline.backend.clone() else {
        return;
    };
    let Some(project) = s.screen.launcher().and_then(|l| l.project.clone()) else {
        return;
    };
    if crate::shell::blank_cleanup::is_deleting_session(s, &project.id, &hit.session) {
        return;
    }
    crate::shell::blank_cleanup::abort_for_session(s, &hit.session);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let (signal, cancelled) = bounded(1);
    let (out, inbox) = bounded(1);
    let model = state(s);
    model.open_error = false;
    model.destination = Some((signal, inbox));
    super::navigation::set_filtered(s, false);
    platform::spawn(async move {
        let Some(_permit) = reads.background(&cancelled).await else {
            return;
        };
        let bind = async {
            let (backend, session, slug) = backend
                .bind_session_placed(&project, &hit.session, false)
                .await?;
            let codenomad_client::timeline::AnchorWindow::Loaded(page) =
                backend.resolve_anchor(&hit.message, &[]).await?
            else {
                return Err("missing destination window".into());
            };
            let row = page
                .rows
                .into_iter()
                .find(|row| row.id == hit.message)
                .ok_or("missing search destination")?;
            Ok((backend, session.title, slug, target, row))
        };
        if let Some(result) = platform::reads::cancellable(&cancelled, bind).await
            && out.send(result).await.is_ok()
        {
            wake();
        }
    });
}
