mod labels;
mod markers;
mod preview;
#[cfg(test)]
mod tests;
mod view;
pub(super) use markers::{marker_match, marker_version};
pub(crate) use view::{HOST, overlay, toggle, trigger};

use super::search_hit::{Landing, SearchHit};
use crate::{
    State,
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
/// The placement proof which scopes the saved copy of the conversation opened.
type Proof = Option<(codenomad_client::backend::HistoryFence, String)>;
type Destination = (
    crate::backend::Backend,
    String,
    String,
    SearchHit,
    Row,
    Proof,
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
struct BodyScroll(std::rc::Rc<std::cell::Cell<rune_theme_codenomad::timeline::ScrollPosition>>);

#[derive(Default)]
pub(super) struct Search {
    open: bool,
    query: TextEdit,
    text: String,
    ranked: bool,
    scope_open: bool,
    frame: Frame,
    body_scroll: BodyScroll,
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
    marker_index: std::cell::RefCell<markers::MarkerIndex>,
}

pub(super) fn covers_point(s: &State, x: f32, y: f32) -> bool {
    if !is_open(s) {
        return false;
    }
    let [rx, ry, rw, rh] = s.transcript_display.timeline.search.frame.0.get();
    rw > 0.0 && rh > 0.0 && x >= rx && x <= rx + rw && y >= ry && y <= ry + rh
}

fn state(s: &mut State) -> &mut Search {
    &mut super::owner(s).search
}

pub(crate) fn available(s: &State) -> bool {
    visible(s)
}

#[cfg(test)]
pub(crate) fn query_text(s: &State) -> &str {
    &s.transcript_display.timeline.search.query.text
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
    search.body_scroll.0.get().offset[1] + search.results_scroll.0.get().offset[1]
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

/// Results of a search carried to a new connection are read again.
pub(super) fn rebound(s: &mut State) {
    if state(s).open {
        invalidate(s);
    }
}

fn set_highlight(s: &mut State, next: Option<SearchHit>) {
    if next.is_some() || s.transcript_display.search_highlight.is_some() {
        super::structure_changed(s);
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
    if event.key == Key::Escape
        && event.mods == rune::Mods::default()
        && state(s).open
        && !state(s).query.is_composing()
    {
        if !tx.key_repeat() {
            if std::mem::take(&mut state(s).scope_open) {
                return true;
            }
            let target = view::return_focus_key(s);
            close(s);
            tx.focus(target, true);
        }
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
    let blocked = s.shell.shortcut_blocked_fn();
    close_key(s, event, tx) || (!blocked(s, event, tx) && open_key(s, event, tx))
}

fn is_deleting_session(s: &State, project_id: &str, session_id: &str) -> bool {
    s.being_deleted(session_id)
        || s.blank_cleanup.is_deleting_session(project_id, session_id)
        || crate::workspace::auto_cleanup_is_deleting_session(s, project_id, session_id)
}

/// The result positions whose conversation is still offered.
fn offered_hits(s: &State) -> Vec<usize> {
    let page = s.transcript_display.timeline.search.page();
    page.into_iter()
        .flat_map(|page| page.hits.iter().enumerate())
        .filter(|(_, hit)| !s.being_deleted(&hit.session))
        .map(|(i, _)| i)
        .collect()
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
        self.results_scroll.0.set(Default::default());
        self.labels.update(Vec::new());
        self.preview = Default::default();
        self.selected = None;
        self.destination = None;
        self.open_error = false;
        self.error = false;
        self.marker_index.get_mut().clear();
        self.due = Some(0.0);
    }
    fn page(&self) -> Option<&Page> {
        match self.results.as_ref()? {
            Ranked::Ranked { page, .. } => Some(page),
            _ => None,
        }
    }
}

#[cfg(test)]
pub(super) fn settle_destination(s: &mut State, tx: &mut Tx) -> bool {
    settle_destination_with(s, tx, crate::launcher::bind_search)
}

pub(crate) fn settle_destination_with(
    s: &mut State,
    tx: &mut Tx,
    bind: impl FnOnce(&mut State, crate::backend::Backend, String, &str, String, Proof, &mut Tx),
) -> bool {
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
            let deleting = destination.as_ref().ok().is_some_and(|(backend, ..)| {
                s.screen
                    .launcher()
                    .and_then(|l| l.project.as_ref())
                    .is_some_and(|project| is_deleting_session(s, &project.id, &backend.session))
            });
            if !deleting
                && let Ok((backend, title, slug, mut hit, row, proof)) = destination
                && crate::workspace::can_change_session(s)
                && !s.screen.launcher().is_some_and(|l| l.pending)
            {
                match hit.landing(s, &[], &row, 0) {
                    Landing::Visible(..) => {
                        close(s);
                        bind(s, backend, title, &slug, hit.message.clone(), proof, tx);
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
    let mut spawned = false;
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
            spawned = true;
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
    let mut settled = false;
    if !spawned {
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
    if crate::preview::is_showing_for_active_session(s)
        || s.paging
        || s.reader
            .as_ref()
            .is_some_and(|reader| reader.defers_scroll())
        || s.transcript_display.timeline.has_pending_jump()
        || s.transcript_display.reading().has_pending_user_jump()
    {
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
        SearchHit::new(&hit, &model.text, model.ranked)
    };
    let visible = s.transcript_display.messages.visible(&s.messages);
    let infer = if s.history_detached { &[] } else { visible };
    let Some(row) = visible.iter().find(|row| row.id == hit.message) else {
        return;
    };
    let steps = s.transcript_display.message_steps(&row.id);
    if matches!(
        candidate.landing(s, infer, row, steps),
        Landing::Visible(..)
    ) {
        state(s).auto_placed = Some(placed_key);
        select(s, 0, tx);
    }
}

fn move_match(s: &mut State, tx: &mut Tx, next: bool) {
    let offered = offered_hits(s);
    let model = state(s);
    let (Some(&first), Some(&last)) = (offered.first(), offered.last()) else {
        if model.due.is_some()
            && model.flight.is_none()
            && !model.text.is_empty()
            && !model.short_query()
        {
            model.due = Some(0.0);
            tx.wake_after(std::time::Duration::ZERO);
        }
        return;
    };
    let index = match model.selected {
        Some(i) if next => offered.iter().copied().find(|&at| at > i).unwrap_or(first),
        Some(i) => offered.iter().copied().rfind(|&at| at < i).unwrap_or(last),
        None if next => first,
        None => last,
    };
    if let Some(hit) = model.page().and_then(|page| page.hits.get(index)) {
        tx.scroll_into_view(view::hit_key(hit));
    }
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
                SearchHit::new(&hit, &model.text, model.ranked)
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
    if !crate::workspace::can_change_session(s) || s.screen.launcher().is_some_and(|l| l.pending) {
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
    if !super::context_visible(s, &hit.role)
        || hit.kind == codenomad_client::search::Kind::Reasoning && !super::reasoning_visible(s)
    {
        super::navigation::refuse_filtered(s);
        return;
    }
    let target = SearchHit::new(&hit, &state(s).text, true);
    let Some(backend) = s.transcript_display.timeline.backend.clone() else {
        return;
    };
    let Some(project) = s.screen.launcher().and_then(|l| l.project.clone()) else {
        return;
    };
    if is_deleting_session(s, &project.id, &hit.session) {
        return;
    }
    let abort_blank_cleanup = s.workspace_hooks.abort_blank_cleanup_for_session;
    abort_blank_cleanup(s, &hit.session);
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
            // Before the read: a change during it expires the proof.
            let fence = backend
                .history_selection_candidate(&project, &hit.session)
                .map(|candidate| candidate.history_fence());
            let (backend, session, slug, stamp) = backend
                .bind_history_selection(&project, &hit.session, false)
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
            let proof = fence.map(|fence| (fence, stamp));
            Ok((backend, session.title, slug, target, row, proof))
        };
        if let Some(result) = platform::reads::cancellable(&cancelled, bind).await
            && out.send(result).await.is_ok()
        {
            wake();
        }
    });
}
