use super::{
    Step, connection,
    dispatch::{self, DispatchContext},
    sync,
};
use crate::{Phase, State, chat, settings, transport::Event};

fn sync_agent_descendants(s: &mut State) -> bool {
    let mut changed = false;
    if let Some(active) = chat::active_session(s)
        && s.agent.is_some()
    {
        let (project_id, children_ver) = s
            .screen
            .launcher()
            .and_then(|l| {
                let conn = l.connection.as_ref()?;
                let project = l.project.as_ref()?;
                Some((project.id.as_str(), conn.session_children_version()))
            })
            .map_or((None, 0), |(pid, ver)| (Some(pid), ver));
        let idle_parent_ver = s
            .workspace
            .as_ref()
            .map_or(0, |ui| ui.session_parent_version());
        let up_to_date = s.agent.as_ref().is_some_and(|agent| {
            agent.descendants_stamp_matches(active, project_id, children_ver, idle_parent_ver)
        });
        if !up_to_date {
            let active_owned = active.to_owned();
            let project_owned = project_id.map(str::to_owned);
            let mut descendants = std::collections::HashSet::new();
            let mut queue = std::collections::VecDeque::from([active_owned.clone()]);
            while let Some(cursor) = queue.pop_front() {
                if descendants.len() >= 256 {
                    break;
                }
                if let Some(l) = s.screen.launcher()
                    && let (Some(conn), Some(project)) = (&l.connection, &l.project)
                {
                    for child in conn.session_children(project, &cursor) {
                        if descendants.insert(child.id.clone()) {
                            queue.push_back(child.id);
                        }
                    }
                }
                if let Some(ui) = s.workspace.as_ref() {
                    for child_id in ui.session_children_ids(&cursor) {
                        if descendants.insert(child_id.clone()) {
                            queue.push_back(child_id);
                        }
                    }
                }
            }
            if let Some(agent) = s.agent.as_mut() {
                changed |= agent.sync_descendants(descendants);
                agent.record_descendants_stamp(
                    active_owned,
                    project_owned,
                    children_ver,
                    idle_parent_ver,
                );
            }
        }
    }
    changed
}

fn poll_previews(s: &mut State, visible: bool) -> bool {
    let mut changed = false;
    if let Some(reader) = &mut s.reader
        && reader.provisional_expired()
        && let Some(prior) = reader.expire_preview()
    {
        (s.messages, s.can_older) = prior;
        s.transcript_display.note_session_candidates_changed();
        s.transcript_display
            .reading_mut()
            .note_content_layout_change();
        crate::timeline::structure_changed(s);
        s.revision += 1;
        changed = true;
    }
    if visible
        && s.messages.is_empty()
        && let Some(backend) = s.transcript_display.messages.backend()
        && let Some(reader) = &mut s.reader
    {
        reader.read_last_messages(backend, &s.wake);
    }
    let upgrading_unhydrated = s
        .reader
        .as_ref()
        .is_some_and(chat::reader::Reader::has_unhydrated_preview);
    // A reader who scrolled up in a disk copy keeps it until the full window replaces it:
    // the short tail could drop the row under their eyes.
    let scrolled_up = upgrading_unhydrated
        && matches!(
            s.transcript_display.reading().live_bookmark(
                s.tool_diff_preferences.history_bounds.get(),
                s.history_detached
            ),
            chat::reading::Bookmark::Message { id, .. } if s.messages.iter().any(|row| row.id == id)
        );
    if let Some(reader) = &mut s.reader {
        reader.forget_finished_live(&s.messages);
    }
    // Last messages already on screen are read again only to complete a reply.
    let completing = !s.messages.is_empty()
        && s.reader
            .as_ref()
            .is_some_and(chat::reader::Reader::has_fast_tail_preview);
    // Rows which arrived live, or were sent, while the last messages were being read.
    let preceding = !s.messages.is_empty()
        && s.reader
            .as_ref()
            .is_some_and(chat::reader::Reader::reading_last_messages);
    if visible
        && (s.messages.is_empty()
            || completing
            || preceding
            || upgrading_unhydrated && !scrolled_up)
        && let Some(backend) = s.transcript_display.messages.backend().cloned()
        && let Some((mut rows, has_older)) = {
            let mut reader = s.reader.take();
            let taken = reader.as_mut().and_then(|reader| {
                reader.take_fast_tail(&backend, &s.wake, |rows| {
                    rows.iter()
                        .any(|row| crate::chat::transcript::row_has_visible_content(s, row))
                })
            });
            s.reader = reader;
            taken
        }
    {
        // Stage-1 fast tail preview paints the visible bottom of a cold session immediately while
        // Stage-2 (`session-history/window`) loads the full authoritative window in parallel.
        if completing {
            // What arrived live since stays: only a reply still unfinished is replaced, never by
            // less than it shows, nor while the live reader writes to it.
            for row in rows {
                let live = s
                    .reader
                    .as_ref()
                    .is_some_and(|reader| reader.holds_live(&row.id));
                if let Some(shown) = s.messages.iter_mut().find(|shown| shown.id == row.id)
                    && !shown.completed
                    && (row.completed || !live)
                    && row.body.len() >= shown.body.len()
                    && row.parts.len() >= shown.parts.len()
                {
                    *shown = row;
                }
            }
        } else if preceding {
            let mut live = std::mem::take(&mut s.messages);
            for row in &mut rows {
                if let Some(index) = live.iter().position(|shown| shown.id == row.id) {
                    // Never over a longer or finished row just read.
                    let shown = live.remove(index);
                    if (shown.completed || !row.completed)
                        && shown.body.len() >= row.body.len()
                        && shown.parts.len() >= row.parts.len()
                    {
                        *row = shown;
                    }
                }
            }
            rows.append(&mut live);
            s.can_older = has_older;
            s.messages = rows;
        } else {
            if upgrading_unhydrated && !s.messages.is_empty() {
                let previous_rows = std::mem::take(&mut s.messages);
                let unchanged = sync::reuse_unchanged_rows(&previous_rows, &mut rows);
                if !unchanged {
                    chat::reader::preserve_anchor_on_displacement(s, &previous_rows, &rows);
                }
            }
            s.can_older = has_older;
            s.messages = rows;
        }
        // Read already cut at a staged undo, so its row is not among them to prove their order.
        // Rows which arrived live, appended above, are not cut.
        if !completing && !preceding {
            s.transcript_display.messages.admit_preview(&s.messages);
        }
        s.transcript_display.note_session_candidates_changed();
        if s.conversation_stream_connected {
            crate::timeline::first_window_visible(s);
        }
        s.transcript_display
            .reading_mut()
            .note_content_layout_change();
        crate::timeline::structure_changed(s);
        s.revision += 1;
        changed = true;
    }
    let upgrading_preview = s
        .reader
        .as_ref()
        .is_some_and(|r| r.has_fast_tail_preview() || r.has_unhydrated_preview());
    if visible
        && (s.messages.is_empty() || upgrading_preview)
        && s.transcript_display.messages.backend().is_some()
        && let Some(page) = s
            .reader
            .as_mut()
            .and_then(chat::reader::Reader::take_prefetched)
    {
        // The broker and point read agree on placement. The live reader still owns activity,
        // attachments and settlement until its fenced sync completes.
        let (mut rows, can_older) = if upgrading_preview {
            (page.rows, page.older.is_some())
        } else {
            sync::initial_viewport(s, page.rows, page.older.is_some())
        };
        if upgrading_preview && !s.messages.is_empty() {
            let previous_rows = std::mem::take(&mut s.messages);
            let unchanged = sync::reuse_unchanged_rows(&previous_rows, &mut rows);
            if !unchanged {
                chat::reader::preserve_anchor_on_displacement(s, &previous_rows, &rows);
            }
        }
        s.can_older = can_older;
        s.messages = rows;
        s.transcript_display.note_session_candidates_changed();
        if s.conversation_stream_connected {
            crate::timeline::first_window_visible(s);
        }
        s.transcript_display
            .reading_mut()
            .note_content_layout_change();
        crate::timeline::structure_changed(s);
        s.revision += 1;
        changed = true;
    }
    changed
}

#[allow(clippy::too_many_arguments)]
pub(super) fn drain_chat(
    s: &mut State,
    limit: usize,
    visible: bool,
    affects_preferences: bool,
    other_same_backend_healthy: bool,
    defer_reader_sync: bool,
    clock: Option<f64>,
    workspace_attention: Option<bool>,
) -> (bool, bool, bool) {
    let visible = visible && crate::launcher::pending_selection(s).is_none();
    let mut changed = false;
    if !crate::launcher::selection_pending(s) {
        if let Some(reader) = &mut s.reader {
            reader.resume_after_selection();
        }
        crate::timeline::resume_after_selection(s);
    }
    changed |= sync_agent_descendants(s);
    let agent_changed = s.agent.as_mut().is_some_and(|a| a.poll());
    changed |= agent_changed;
    let mut session_deleted = false;
    if agent_changed
        && s.reader
            .as_ref()
            .is_some_and(chat::reader::Reader::independent_status)
        && let Some(agent) = &s.agent
        && agent.online
        && agent.known
        && s.phase != Phase::Failed
    {
        let running = s.reader.as_ref().and_then(chat::reader::Reader::running);
        s.phase = if running.unwrap_or(agent.running) {
            Phase::Streaming
        } else {
            Phase::Ready
        };
        s.revision += 1;
    }
    let mut drained = false;
    for _ in 0..limit {
        let observation = s.incoming.as_ref().and_then(|r| r.try_recv().ok());
        let content_lane = observation.is_none();
        let event = observation.or_else(|| {
            let history_bounds = s.tool_diff_preferences.history_bounds.get();
            let reading = s.transcript_display.reading();
            let cached_gap =
                s.history_detached || s.reader.as_ref().is_some_and(chat::reader::Reader::has_gap);
            s.reader.as_mut().and_then(|reader| {
                reader.take_next(
                    defer_reader_sync,
                    reading,
                    history_bounds,
                    cached_gap,
                    clock,
                )
            })
        });
        let Some(event) = event else {
            drained = !s
                .reader
                .as_ref()
                .is_some_and(chat::reader::Reader::has_deferred_sync);
            break;
        };
        let Some(event) = dispatch::normalize_navigation(s, event, &mut changed) else {
            continue;
        };
        if !matches!(&event, Event::AuthenticationRequired(..)) {
            crate::timeline::observe(s, &event);
        }
        let stale_activity = matches!(&event, Event::ReaderSync { version, .. } | Event::GuardedReaderSync { version, .. }
            if s.reader.as_ref().is_some_and(|reader| reader.activity_after(*version)));
        settings::connection_event_with_peer(
            s,
            &event,
            affects_preferences,
            other_same_backend_healthy,
        );
        let step = dispatch::dispatch_event(
            s,
            event,
            DispatchContext {
                visible,
                affects_preferences,
                content_lane,
                stale_activity,
                clock,
                workspace_attention,
            },
            &mut session_deleted,
        );
        match step {
            Step::Applied => {
                s.revision += 1;
                changed = true;
            }
            Step::SkipChanged => {
                changed = true;
            }
            Step::Skip => {}
        }
    }
    if drained && let Some((attempted, outcome)) = s.composer.deferred_prompt_receipt.take() {
        (s.composer.chat_hooks().acknowledge)(s, &attempted, outcome);
        std::mem::take(&mut s.composer.restored);
        chat::capture_workspace(s);
        s.revision += 1;
        changed = true;
    }
    if connection::handle_incoming_closed(s) {
        changed = true;
    }
    changed |= poll_previews(s, visible);
    if chat::tools::children::Children::poll_and_promote(s)
        | super::super::receipts::Receipts::poll(s, visible)
    {
        s.revision += 1;
        changed = true;
    }
    changed |= chat::reader::settle_discarded_inbox(s);
    let media_changed = if visible {
        chat::media::poll_in_view(s)
    } else {
        s.transcript_display.pictures.dismiss_overlays()
    };
    if media_changed {
        let before = s.revision;
        s.revision += 1;
        s.transcript_display
            .pictures
            .advance_verified_revision(before, s.revision);
        changed = true;
    }
    (
        changed | chat::usage::family::Totals::poll(s),
        session_deleted,
        !drained,
    )
}
