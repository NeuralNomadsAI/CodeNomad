use super::{
    ScanUpdate, conversation_shown, demanded, filters,
    lifecycle::{cancel_scan, drop_uncacheable_outline, revoke_outline, suspend_view},
    navigation, owner, preview,
    reflow::{flush_deferred_keep_passage, on_rail_visibility_change},
    reproject, search, sync_outline_mutation,
};
use crate::{State, platform};
use codenomad_client::{bounded, timeline::OutlineIdentityChanged};
use std::sync::Arc;

fn project_root(s: &State) -> Option<&str> {
    Some(s.screen.launcher()?.project.as_ref()?.path.as_str())
}

fn awaiting_initial_window(s: &State) -> bool {
    s.reader
        .as_ref()
        .is_some_and(|reader| !reader.is_installed() && !reader.can_retry())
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
        if was_shown {
            on_rail_visibility_change(s, tx, input_waiting, false);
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
    let first_frame_drawn = !(s.workspace_hooks.panel_reads_deferred)(s);
    let awaiting_initial_window = awaiting_initial_window(s);
    let t = &s.transcript_display.timeline;
    if t.online
        && first_frame_drawn
        && !awaiting_initial_window
        && !t.selection_suspended
        && t.refresh
        && t.scan.is_none()
        && let Some((backend, fence)) = t.backend.as_ref().and_then(|backend| {
            let fence = backend.history_fence();
            fence.is_current().then(|| (backend.clone(), fence))
        })
        && (t.cold_only
            || t.outline.is_some()
            || project.is_none()
            || crate::workspace::outlines::prepare_seed(s))
    {
        let t = owner(s);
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
    let filters = crate::settings::timeline_filters(s);
    changed |= owner(s).sync_rail(&filters);
    let shown = owner(s).has_raw_markers || !owner(s).markers.is_empty();
    if !shown {
        owner(s).rail_bounds.0.set([0.0; 4]);
    }
    let was_shown = std::mem::replace(&mut owner(s).rail_shown, shown);
    if shown != was_shown {
        changed = true;
        on_rail_visibility_change(s, tx, input_waiting, false);
    }
    changed | navigation::poll(s, tx) | preview::poll(s, tx)
}

#[cfg(test)]
#[test]
fn web_preview_yields_the_timeline_column_until_closed() {
    let mut state = crate::init();
    state.phase = crate::Phase::Ready;
    let timeline = owner(&mut state);
    timeline.width = 1200.0;
    timeline.live = true;
    timeline.outline = Some(Arc::new(codenomad_client::timeline::Outline {
        entries: vec![codenomad_client::timeline::Entry {
            id: "older-message".into(),
            seq: 1,
            kind: codenomad_client::timeline::Kind::User,
            tools: 0,
            reasoning: 0,
            text: Some(1),
            tool_name: None,
            tool_names: None,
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
