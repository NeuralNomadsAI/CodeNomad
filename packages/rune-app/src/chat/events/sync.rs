use super::Step;
#[cfg(target_arch = "wasm32")]
use crate::platform;
use crate::{Phase, State, chat, git, transport::Event};

pub(super) fn handle_sync(
    s: &mut State,
    event: Event,
    visible: bool,
    stale_activity: bool,
    clock: Option<f64>,
) -> Step {
    // Taken before anything can return: a page which is not installed leaves no proof behind.
    let proof = s
        .reader
        .as_mut()
        .and_then(|reader| reader.read_proof.take())
        .map(|proof| *proof);
    let (page, reader_version, admitted_fence) = match event {
        Event::Sync(page) => (page, None, None),
        Event::ReaderSync { page, version } => (page, Some(version), None),
        Event::GuardedReaderSync {
            page,
            version,
            fence,
        } => {
            if !fence.is_current() {
                let installed = visible
                    && !page.rows.is_empty()
                    && install_initial_preview(
                        s,
                        page.rows,
                        page.older.is_some(),
                        fence.boundary(),
                    );
                if let Some(reader) = &mut s.reader {
                    reader.refresh_stale_initial_window();
                }
                return if installed {
                    Step::SkipChanged
                } else {
                    Step::Skip
                };
            }
            if !stale_activity {
                if let Some(reader) = &mut s.reader {
                    reader.observed_running(page.running, version, s.phase.running());
                }
                if let Some(agent) = &mut s.agent {
                    agent.observe_running(page.running);
                }
            }
            (page, Some(version), Some(fence.boundary()))
        }
        _ => return Step::Skip,
    };
    let newly_connected = !s.conversation_stream_connected;
    s.conversation_stream_connected = true;
    #[cfg(target_arch = "wasm32")]
    platform::pairing::observe_conversation_authenticated(s, newly_connected);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = newly_connected;
    if s.reader.is_none() {
        // Direct startup also uses Reconnecting to stage a fresh transcript read.
        s.status_permissions.synchronized();
        s.status_services.synchronized();
    }
    let fallback_bookmark = match chat::reader::reconcile_bookmark_for_sync(s, &page) {
        chat::reader::Reconcile::Refetch => return Step::Applied,
        chat::reader::Reconcile::Keep => None,
        chat::reader::Reconcile::FallbackBookmark(bookmark) => Some(bookmark),
    };
    let sync_undo = if let Some(version) = reader_version
        && !s.messages.is_empty()
        && s.reader
            .as_ref()
            .is_some_and(|r| r.is_resuming() && !r.provisional() && !r.history_changed)
    {
        let authoritative_first = s.messages.iter().find(|r| !s.composer.is_optimistic(&r.id));
        let authoritative_last = s
            .messages
            .iter()
            .rfind(|r| !s.composer.is_optimistic(&r.id));
        let trimmed_older = page.older.is_some()
            && authoritative_first.is_some_and(|first| !page.rows.iter().any(|r| r.id == first.id));
        let trimmed_newer = page.newer.is_some()
            && authoritative_last.is_some_and(|last| !page.rows.iter().any(|r| r.id == last.id));
        (trimmed_older || trimmed_newer).then(|| {
            let mut prev_rows = std::mem::take(&mut s.messages);
            prev_rows.retain(|r| !s.composer.is_optimistic(&r.id));
            (
                version,
                page.clone(),
                prev_rows,
                s.can_older,
                s.history_detached,
                trimmed_older,
                trimmed_newer,
            )
        })
    } else {
        None
    };
    let had_sync_undo = sync_undo.is_some();
    let saved_scroll = s.transcript_display.reading().scroll_snapshot();
    if let Some(reader) = &mut s.reader {
        reader.clear_sync_undo();
        if let Some((
            version,
            page_copy,
            prev_rows,
            prev_can_older,
            prev_detached,
            trimmed_older,
            trimmed_newer,
        )) = sync_undo
        {
            reader.save_sync_undo(
                page_copy,
                version,
                prev_rows,
                prev_can_older,
                prev_detached,
                trimmed_older,
                trimmed_newer,
                fallback_bookmark,
                saved_scroll,
                clock,
            );
        }
        reader.install(page.newer.is_some());
        reader.note_filter_installed();
        reader.sync_activity(stale_activity, page.running);
    }
    if s.reader
        .as_ref()
        .is_some_and(chat::reader::Reader::has_pending_scroll)
    {
        s.transcript_display.reading().note_programmatic_scroll();
    }
    s.composer
        .picker
        .set_attachments_supported(page.user_file_references);
    git::online(s, true);
    if let Some(files) = &mut s.files {
        files.online(true);
    }
    if let Some(a) = s.agent.as_mut()
        && !a.is_scope_missing()
        && (!a.online || (!a.known && !a.is_reading()) || a.running != page.running)
    {
        a.online = true;
        if !s.composer.picker.commands_settled() {
            s.composer.picker.refresh_commands(&s.reads, &s.wake);
        }
        a.refresh(false);
    }
    let mut page = page;
    s.composer.clear_optimistic(None);
    let previous_rows = if !had_sync_undo {
        std::mem::take(&mut s.messages)
    } else {
        Vec::new()
    };
    let unchanged = reuse_unchanged_rows(&previous_rows, &mut page.rows);
    if !previous_rows.is_empty() && !unchanged {
        chat::reader::preserve_anchor_on_displacement(s, &previous_rows, &page.rows);
    }
    s.messages = page.rows;
    s.transcript_display
        .live_shells
        .reconcile_authoritative(&s.messages);
    s.transcript_display.messages.admit_window(&s.messages);
    s.transcript_display.note_session_candidates_changed();
    chat::queue::prune_committed(s);
    s.history_detached = s.reader.is_some() && page.newer.is_some();
    crate::timeline::restore_search(s);
    crate::timeline::restore_locked_marker(s);
    if s.history_detached {
        s.transcript_display.tool_clock.pause();
    } else {
        s.transcript_display.tool_clock.resume();
    }
    (s.composer.chat_hooks().reconcile)(s);
    s.can_older = page.older.is_some();
    // An earlier snapshot may already have been queued before the gesture.
    // The page offer or its cancellation alone settles that gesture.
    if s.transcript_display.timeline.paging.is_none() {
        s.paging = false;
        let keep_retry = matches!(
            s.transcript_display.timeline.page_retry,
            Some(crate::transport::HistoryEdge::Before | crate::transport::HistoryEdge::Oldest)
                if page.older.is_some()
        ) || matches!(
            s.transcript_display.timeline.page_retry,
            Some(crate::transport::HistoryEdge::After) if page.newer.is_some()
        );
        if !keep_retry {
            s.history_error = false;
            s.transcript_display.timeline.page_retry = None;
        }
    }
    // A newer activity event can run ahead of a snapshot in the content lane.
    let running = if stale_activity {
        s.reader
            .as_ref()
            .is_some_and(|reader| reader.running() == Some(true) || reader.is_settling())
    } else {
        page.running
    };
    s.phase = if running {
        Phase::Streaming
    } else {
        Phase::Ready
    };
    s.loading_from_connected_workspace = false;
    s.stream_offline = false;
    // A tab in the background keeps the proof too: nothing reads it again when it is shown.
    chat::session_cache::adopt_read_proof(s, proof);
    if visible {
        if let Some(admitted) = admitted_fence
            && let Some((_, old)) = s
                .reader
                .as_mut()
                .and_then(|reader| reader.snapshot_scope.as_deref_mut())
            && old.placement_current()
        {
            *old = admitted;
        }
        chat::session_cache::remember(s);
    }
    chat::reader::arm_backfill(s, true);
    Step::Applied
}

pub(super) fn handle_revert_changed(s: &mut State) {
    chat::session_cache::invalidate_current(s);
    chat::reader::refresh_window(s);
    // Unlike a mere expiry: provisional rows may hold what was just undone.
    if let Some(reader) = &mut s.reader
        && reader.provisional()
    {
        (s.messages, s.can_older) = reader.drop_preview();
        s.transcript_display.note_session_candidates_changed();
        s.transcript_display
            .reading_mut()
            .note_content_layout_change();
        crate::timeline::structure_changed(s);
    }
    s.transcript_display.messages.invalidate_boundary();
}

pub(super) fn install_initial_preview(
    s: &mut State,
    rows: Vec<crate::history::Row>,
    can_older: bool,
    boundary: codenomad_client::backend::HistoryFence,
) -> bool {
    let upgrading_unhydrated = s
        .reader
        .as_ref()
        .is_some_and(chat::reader::Reader::has_unhydrated_preview);
    if (!s.messages.is_empty() && !upgrading_unhydrated)
        || rows.is_empty()
        || !s
            .reader
            .as_mut()
            .is_some_and(|reader| reader.mark_initial_preview(boundary))
    {
        return false;
    }
    let (mut rows, can_older) = if upgrading_unhydrated {
        (rows, can_older)
    } else {
        initial_viewport(s, rows, can_older)
    };
    if upgrading_unhydrated && !s.messages.is_empty() {
        let previous_rows = std::mem::take(&mut s.messages);
        let unchanged = reuse_unchanged_rows(&previous_rows, &mut rows);
        if !unchanged {
            chat::reader::preserve_anchor_on_displacement(s, &previous_rows, &rows);
        }
    }
    s.messages = rows;
    s.transcript_display.note_session_candidates_changed();
    s.can_older = can_older;
    s.transcript_display
        .reading_mut()
        .note_content_layout_change();
    crate::timeline::first_window_visible(s);
    s.revision += 1;
    true
}

pub(crate) fn reuse_unchanged_rows(
    previous: &[crate::history::Row],
    next: &mut [crate::history::Row],
) -> bool {
    if previous.is_empty() {
        return next.is_empty();
    }
    let mut by_id = std::collections::HashMap::with_capacity(previous.len());
    for (index, row) in previous.iter().enumerate() {
        by_id.insert(row.id.as_str(), (index, row));
    }
    let mut exact = previous.len() == next.len();
    for (next_index, row) in next.iter_mut().enumerate() {
        if let Some(&(prev_index, prev)) = by_id.get(row.id.as_str())
            && (std::sync::Arc::ptr_eq(prev, row) || **prev == **row)
        {
            *row = prev.clone();
            if prev_index != next_index {
                exact = false;
            }
        } else {
            exact = false;
        }
    }
    exact
}

pub(super) fn initial_viewport(
    s: &State,
    mut rows: Vec<crate::history::Row>,
    can_older: bool,
) -> (Vec<crate::history::Row>, bool) {
    let first_rows = chat::reader::FIRST_DRAW_ROWS;
    if s.reader
        .as_ref()
        .is_some_and(|reader| reader.awaiting_first_draw().is_some())
        && rows.len() > first_rows
    {
        let start = chat::transcript::tail_start_for_visible_rows(s, &rows, first_rows);
        if start > 0 {
            rows = rows.split_off(start);
            return (rows, true);
        }
    }
    (rows, can_older)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Page;

    fn empty_page(running: bool) -> Page {
        Page {
            rows: Vec::new(),
            older: None,
            newer: None,
            running,
            user_file_references: true,
        }
    }

    #[test]
    fn handle_sync_does_not_cancel_in_flight_agent_hint_refresh_and_still_recovers_stale_state() {
        let mut s = crate::init();
        let (handle, _rx) = crate::agent::Handle::test_connected_for_session("ses-sync");
        s.agent = Some(crate::agent::Ui::new(handle));

        // 1. AgentHint(true) brings the agent online and starts all four reads.
        s.agent
            .as_mut()
            .unwrap()
            .test_finish_session_read(false, false);
        super::super::connection::handle_agent_hint(&mut s, true);
        let before = s.agent.as_ref().unwrap().test_refresh_state();
        assert!(
            before.0 && !before.1,
            "AgentHint(true) must start an in-flight session read with no trailing read queued"
        );

        // 2. Initial sync arriving while that read is still in flight must NOT bump
        //    permissions/forms generations or queue a trailing session read when `running` matches.
        let step = handle_sync(&mut s, Event::Sync(empty_page(false)), true, false, None);
        assert!(matches!(step, Step::Applied));
        let after_in_flight = s.agent.as_ref().unwrap().test_refresh_state();
        assert_eq!(
            after_in_flight, before,
            "handle_sync must not cancel or re-queue an active AgentHint(true) refresh"
        );

        // 2b. A sync with `running: true` arriving while `!known && reading` (when local `running`
        //     defaults to `false`) MUST still trigger a refresh so running state and controls catch up.
        let step = handle_sync(&mut s, Event::Sync(empty_page(true)), true, false, None);
        assert!(matches!(step, Step::Applied));
        let after_running_sync = s.agent.as_ref().unwrap().test_refresh_state();
        assert!(
            after_running_sync.0
                && after_running_sync.1
                && after_running_sync.2 > before.2
                && after_running_sync.3 > before.3,
            "handle_sync(running: true) during !known && reading must queue a trailing session read and refresh permissions/forms"
        );

        // 3. When the initial read fails (`!known && !reading`), handle_sync MUST retry.
        s.agent
            .as_mut()
            .unwrap()
            .test_finish_session_read(false, false);
        let step = handle_sync(&mut s, Event::Sync(empty_page(false)), true, false, None);
        assert!(matches!(step, Step::Applied));
        let after_failed = s.agent.as_ref().unwrap().test_refresh_state();
        assert!(
            after_failed.0
                && after_failed.2 > after_running_sync.2
                && after_failed.3 > after_running_sync.3,
            "handle_sync must refresh when !known and no read is in flight"
        );

        // 4. Once known with `running == false`, a sync with `running == true` MUST refresh.
        s.agent
            .as_mut()
            .unwrap()
            .test_finish_session_read(true, false);
        let before_stale = s.agent.as_ref().unwrap().test_refresh_state();
        let step = handle_sync(&mut s, Event::Sync(empty_page(true)), true, false, None);
        assert!(matches!(step, Step::Applied));
        let after_stale = s.agent.as_ref().unwrap().test_refresh_state();
        assert!(
            after_stale.0 && after_stale.2 > before_stale.2 && after_stale.3 > before_stale.3,
            "handle_sync must refresh when known running state diverges from page.running"
        );

        // 5. When offline (`!online`), handle_sync MUST bring the agent online and refresh
        //    even if a pre-offline read is still marked in flight.
        s.agent.as_mut().unwrap().mark_offline();
        let before_offline = s.agent.as_ref().unwrap().test_refresh_state();
        let step = handle_sync(&mut s, Event::Sync(empty_page(true)), true, false, None);
        assert!(matches!(step, Step::Applied));
        let after_offline = s.agent.as_ref().unwrap().test_refresh_state();
        assert!(s.agent.as_ref().unwrap().online);
        assert!(
            after_offline.2 > before_offline.2 && after_offline.3 > before_offline.3,
            "handle_sync must refresh when transitioning from offline to online"
        );
    }
}
