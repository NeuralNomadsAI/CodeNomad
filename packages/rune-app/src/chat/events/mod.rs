pub(crate) mod connection;
mod content;
mod sync;
mod workspace;

use crate::{
    Phase, State, chat, composer, settings,
    transport::{self, Event},
    workspace as app_workspace,
};

#[derive(Clone, Copy)]
pub(super) enum Step {
    Applied,
    Skip,
    SkipChanged,
}

pub(crate) fn confirms_prompt(event: &Event, id: &str, role: &str) -> bool {
    use codenomad_client::inbox::InboxDelta;
    let matches_row = |row: &crate::Message| row.id == id && row.role == role;
    match event {
        Event::ShellObserved { id: observed } => role == "shell" && observed == id,
        Event::Message(row) => matches_row(row),
        Event::History(rows) => rows.iter().any(|row| matches_row(row)),
        Event::Sync(page) | Event::ReaderSync { page, .. } => {
            page.rows.iter().any(|row| matches_row(row))
        }
        Event::GuardedReaderSync { page, fence, .. } => {
            fence.is_current() && page.rows.iter().any(|row| matches_row(row))
        }
        Event::ReaderNavigation {
            page,
            fence,
            preview: false,
            ..
        } => fence.is_current() && page.rows.iter().any(|row| matches_row(row)),
        Event::Inbox {
            items,
            authoritative: true,
            fence,
        } if role == "user" => {
            fence.as_ref().is_none_or(|fence| fence.is_valid())
                && items.iter().any(|item| item.id == id)
        }
        Event::InboxDelta(InboxDelta::Upsert(item)) if role == "user" => item.id == id,
        Event::InboxDelta(
            InboxDelta::Delivery { id: native, .. } | InboxDelta::Removed(native),
        ) if role == "user" => native == id,
        _ => false,
    }
}

pub(super) fn defer_prompt_receipt(
    s: &State,
    attempted: &str,
    outcome: &transport::PromptOutcome,
) -> bool {
    s.composer.pending_prompt_id() == Some(attempted)
        && match outcome {
            transport::PromptOutcome::Rejected => true,
            transport::PromptOutcome::Confirmed(id) => id != attempted,
            transport::PromptOutcome::Unconfirmed => false,
        }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ChatPoll {
    pub(crate) changed: bool,
    pub(crate) has_more: bool,
}

pub(crate) fn poll_chat(s: &mut State, limit: usize) -> bool {
    let (changed, deleted, _) = drain_chat(s, limit, true, true, false, None);
    if deleted {
        app_workspace::note_session_deleted(s);
    }
    changed
}

pub(crate) fn poll_hidden_chat(
    s: &mut State,
    limit: usize,
    active_has_stream: bool,
) -> (bool, bool) {
    let (changed, deleted, _) = drain_chat(s, limit, false, !active_has_stream, false, None);
    (changed, deleted)
}

pub(crate) fn poll_chat_for_window(
    s: &mut State,
    limit: usize,
    defer_reader_sync: bool,
    clock: f64,
) -> ChatPoll {
    let (changed, deleted, has_more) =
        drain_chat(s, limit, true, true, defer_reader_sync, Some(clock));
    if deleted {
        app_workspace::note_session_deleted(s);
    }
    ChatPoll { changed, has_more }
}

/// Applies all queued conversation events on the active tab during tab closure without discarding
/// non-deletion updates if closure is deferred, returning whether `Event::SessionDeleted` arrived.
pub(crate) fn drain_active_incoming_deleted(s: &mut State) -> bool {
    let _ = chat::reader::settle_discarded_inbox(s);
    drain_chat(s, 1024, true, true, false, None).1
}

/// Drains queued prompt confirmations and `Event::SessionDeleted` from the outgoing session's
/// incoming and reader channels before leaving or rebinding that session, without starting new
/// refreshes on the session being left.
pub(crate) fn drain_outgoing_incoming_deleted(s: &mut State) -> bool {
    let _ = chat::reader::settle_discarded_inbox(s);
    let mut session_deleted = false;
    let mut receipt = s.composer.deferred_prompt_receipt.take();
    let shell_id = s
        .composer
        .outgoing_attempt()
        .and_then(|(id, role)| (role == "shell").then_some(id))
        .or_else(|| s.composer.restored_shell_receipt_id())
        .map(str::to_owned);
    let mut shell_seen = false;
    for _ in 0..1024 {
        let observation = s.incoming.as_ref().and_then(|r| r.try_recv().ok());
        let event = observation.or_else(|| {
            let history_bounds = s.tool_diff_preferences.history_bounds.get();
            let reading = s.transcript_display.reading();
            let cached_gap =
                s.history_detached || s.reader.as_ref().is_some_and(chat::reader::Reader::has_gap);
            s.reader.as_mut().and_then(|reader| {
                reader.take_next(false, reading, history_bounds, cached_gap, None)
            })
        });
        let Some(event) = event else { break };
        let event = match event {
            Event::ReaderNavigation {
                page,
                version,
                fence,
                preview: false,
            } if fence.is_current() => Event::ReaderSync { page, version },
            event => event,
        };
        shell_seen |= shell_id
            .as_ref()
            .is_some_and(|id| confirms_prompt(&event, id, "shell"));
        match event {
            Event::SessionDeleted => session_deleted = true,
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::PanelScriptsChanged) => {
                s.panel_scripts.revalidate();
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::PanelNotesChanged {
                id,
            }) => {
                s.panel_scripts.notes_changed(&id);
            }
            Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::PanelPluginDataChanged {
                    id,
                    plugin_id,
                    scope,
                    session_id,
                },
            ) => {
                s.panel_scripts.plugin_data_changed(
                    id.as_deref(),
                    &plugin_id,
                    &scope,
                    session_id.as_deref(),
                );
            }
            Event::Workspace(
                event @ (codenomad_client::transport::WorkspaceEvent::PluginsChanged { .. }
                | codenomad_client::transport::WorkspaceEvent::SessionGoalChanged { .. }
                | codenomad_client::transport::WorkspaceEvent::IntegrationsChanged {
                    ..
                }
                | codenomad_client::transport::WorkspaceEvent::IntegrationCatalogChanged {
                    ..
                }
                | codenomad_client::transport::WorkspaceEvent::ServicesConfigChanged {
                    ..
                }
                | codenomad_client::transport::WorkspaceEvent::ShellExited { .. }),
            ) => s.status_services.event(&event),
            Event::InboxDelta(delta) => match &delta {
                codenomad_client::inbox::InboxDelta::Upsert(item) => {
                    composer::confirm_unconfirmed_id(s, &item.id);
                }
                codenomad_client::inbox::InboxDelta::Delivery { id, .. }
                | codenomad_client::inbox::InboxDelta::Removed(id) => {
                    composer::confirm_unconfirmed_id(s, id);
                }
            },
            Event::Inbox {
                items,
                authoritative: true,
                ..
            } => {
                for item in &items {
                    composer::confirm_unconfirmed_id(s, &item.id);
                }
            }
            Event::PromptAcknowledged { attempted, outcome } => {
                if shell_id.as_ref() == Some(&attempted)
                    || defer_prompt_receipt(s, &attempted, &outcome)
                {
                    receipt = Some((attempted, outcome));
                } else {
                    composer::acknowledge(s, &attempted, outcome);
                }
            }
            Event::Message(m) => {
                if m.role == "user" {
                    composer::confirm_unconfirmed_id(s, &m.id);
                }
            }
            Event::History(messages) => {
                for m in &messages {
                    if m.role == "user" {
                        composer::confirm_unconfirmed_id(s, &m.id);
                    }
                }
            }
            Event::Sync(page) | Event::ReaderSync { page, .. } => {
                for m in &page.rows {
                    if m.role == "user" {
                        composer::confirm_unconfirmed_id(s, &m.id);
                    }
                }
            }
            Event::GuardedReaderSync { page, fence, .. } if fence.is_current() => {
                for m in &page.rows {
                    if m.role == "user" {
                        composer::confirm_unconfirmed_id(s, &m.id);
                    }
                }
            }
            _ => {}
        }
    }
    let _ = chat::reader::settle_discarded_inbox(s);
    if shell_seen && let Some(id) = shell_id {
        composer::observe_shell(s, &id);
    }
    if let Some((attempted, outcome)) = receipt {
        composer::acknowledge(s, &attempted, outcome);
    }
    session_deleted
}

fn drain_chat(
    s: &mut State,
    limit: usize,
    visible: bool,
    affects_preferences: bool,
    defer_reader_sync: bool,
    clock: Option<f64>,
) -> (bool, bool, bool) {
    let mut changed = false;
    if !crate::launcher::selection_pending(s) {
        if let Some(reader) = &mut s.reader {
            reader.resume_after_selection();
        }
        crate::timeline::resume_after_selection(s);
    }
    if let Some(active) = crate::workspace::active_session(s)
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
        let idle_parent_ver = crate::workspace::session_parent_version(s);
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
                for child_id in crate::workspace::session_children_ids(s, &cursor) {
                    if descendants.insert(child_id.clone()) {
                        queue.push_back(child_id);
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
        let event = match event {
            Event::ReaderNavigation {
                page,
                version,
                fence,
                preview,
            } if fence.is_current() => {
                if preview {
                    if let Some(reader) = &mut s.reader {
                        if reader.resuming_latest() && !s.messages.is_empty() {
                            if reader.preview_latest(
                                fence,
                                s.transcript_display.reading(),
                                (&mut s.messages, &mut s.can_older),
                                page,
                            ) {
                                s.transcript_display.note_session_candidates_changed();
                                s.transcript_display
                                    .reading_mut()
                                    .note_content_layout_change();
                                crate::timeline::structure_changed(s);
                                s.revision += 1;
                                changed = true;
                            }
                        } else if s.messages.is_empty() && reader.preview_initial(fence, &page) {
                            s.can_older = page.older.is_some();
                            s.messages = page.rows;
                            s.transcript_display.note_session_candidates_changed();
                            crate::timeline::first_window_visible(s);
                            s.revision += 1;
                            changed = true;
                        }
                    }
                    continue;
                }
                Event::ReaderSync { page, version }
            }
            Event::ReaderNavigation { preview, fence, .. } => {
                if !preview
                    && fence.placement_current()
                    && let Some(reader) = &mut s.reader
                    && (reader.resuming_oldest() || reader.resuming_latest())
                {
                    reader.restart_resume();
                }
                continue;
            }
            event => event,
        };
        crate::timeline::observe(s, &event);
        let stale_activity = matches!(&event, Event::ReaderSync { version, .. } | Event::GuardedReaderSync { version, .. }
            if s.reader.as_ref().is_some_and(|reader| reader.activity_after(*version)));
        settings::connection_event(s, &event, affects_preferences);
        let step = match event {
            Event::Connected(backend) => {
                connection::handle_connected(s, backend, affects_preferences);
                Step::Applied
            }
            Event::AgentHint(catalog) => {
                connection::handle_agent_hint(s, catalog);
                Step::Applied
            }
            Event::UpstreamReady => {
                if let Some(reader) = &mut s.reader {
                    reader.stream_reconnected();
                }
                if let Phase::StreamDisconnected { running } = s.phase
                    && s.reader
                        .as_ref()
                        .is_some_and(chat::reader::Reader::has_visible_window)
                {
                    // The live conversation remains bound during an event gap. Reconciliation
                    // still fences history-dependent actions via the reader's own state.
                    s.stream_offline = false;
                    s.phase = if running {
                        Phase::Streaming
                    } else {
                        Phase::Ready
                    };
                }
                Step::Applied
            }
            Event::AgentControl(lane) => {
                if let Some(a) = s.agent.as_mut() {
                    match lane {
                        codenomad_client::transport::AgentLane::Session => a.refresh_session(false),
                        codenomad_client::transport::AgentLane::Permissions => {
                            a.refresh_permissions()
                        }
                        codenomad_client::transport::AgentLane::Forms => a.refresh_forms(),
                        codenomad_client::transport::AgentLane::ExternalRequests => {
                            a.refresh_external_requests()
                        }
                    }
                }
                Step::Applied
            }
            Event::ExternalRequestResolved { form, id } => {
                if let Some(a) = s.agent.as_mut() {
                    a.resolve_external_request(form, &id);
                }
                Step::Applied
            }
            Event::SessionUsage(usage) => {
                if let Some(agent) = &mut s.agent {
                    agent.observe_usage(usage);
                }
                Step::Applied
            }
            Event::FamilyUsage(change) => {
                if s.transcript_display.usage_family.event(change) {
                    Step::Applied
                } else {
                    Step::Skip
                }
            }
            Event::ObservedRunning { running, version } => {
                connection::handle_observed_running(s, running, version);
                Step::Applied
            }
            Event::ProviderUsageWatch(watch) => {
                s.status_usage.watch(watch);
                Step::Applied
            }
            Event::Workspace(event) => workspace::handle_workspace(s, event),
            Event::Preferences(owner) => {
                connection::handle_preferences(s, owner);
                Step::Applied
            }
            Event::InitialWindowPreview {
                rows,
                can_older,
                boundary,
            } => {
                if visible && sync::install_initial_preview(s, rows, can_older, boundary) {
                    Step::SkipChanged
                } else {
                    Step::Skip
                }
            }
            event @ (Event::Sync(_)
            | Event::ReaderSync { .. }
            | Event::GuardedReaderSync { .. }) => {
                sync::handle_sync(s, event, visible, stale_activity, clock)
            }
            Event::Older(page) => {
                chat::reader::install_page(s, page, None);
                Step::Applied
            }
            Event::PageOffered {
                page,
                admit,
                cancelled,
            } => {
                if let Some(edge) = chat::reader::admit_page(s, &cancelled, || admit.accept()) {
                    chat::reader::install_page(s, page, Some(edge));
                }
                Step::Applied
            }
            Event::Reconnecting => {
                connection::handle_reconnecting(s, false);
                Step::Applied
            }
            Event::ConnectionLost => {
                connection::handle_reconnecting(s, true);
                Step::Applied
            }
            Event::PagingFailed => {
                chat::reader::cancel_page(s);
                s.paging = false;
                s.history_error = true;
                Step::Applied
            }
            Event::RevertChanged => {
                sync::handle_revert_changed(s);
                Step::Applied
            }
            Event::PageFailed(cancelled) => {
                chat::reader::admit_page(s, &cancelled, || false);
                Step::Applied
            }
            Event::Anchor {
                ticket,
                page,
                admit,
            } => {
                crate::timeline::admit(s, ticket, page, admit);
                Step::Applied
            }
            Event::AnchorFailed(ticket) => {
                crate::timeline::failed(s, ticket);
                Step::Applied
            }
            Event::ReaderNavigation { .. } => Step::Skip,
            Event::HistoryInvalidated => {
                connection::handle_history_invalidated(s);
                Step::Applied
            }
            Event::SessionDeleted => {
                session_deleted = true;
                connection::handle_history_invalidated(s);
                Step::Applied
            }
            Event::WorkspaceMissing => {
                connection::handle_workspace_missing(s);
                Step::Applied
            }
            Event::History(messages) => {
                content::handle_history(s, messages);
                Step::Applied
            }
            Event::Message(m) => {
                content::handle_message(s, m);
                Step::Applied
            }
            Event::Inbox {
                items,
                authoritative,
                fence,
            } => content::handle_inbox(s, items, authoritative, fence),
            Event::InboxDelta(delta) => content::handle_inbox_delta(s, delta, visible),
            Event::InboxFailed => {
                s.transcript_display.queue.failed();
                Step::Applied
            }
            Event::PromptAcknowledged { attempted, outcome } => {
                content::handle_prompt_acknowledged(s, attempted, outcome);
                Step::Applied
            }
            Event::ShellObserved { id } => {
                composer::observe_shell(s, &id);
                Step::Applied
            }
            Event::Text(id, event) => content::handle_text(s, id, event, visible, clock),
            Event::Reasoning(id, event) => content::handle_reasoning(s, id, event, visible, clock),
            Event::StepUsage(id, usage) => content::handle_step_usage(s, id, usage),
            Event::Tool(id, tool) => content::handle_tool(s, id, tool, visible),
            Event::Done => {
                s.phase = Phase::Ready;
                s.transcript_display.reset_stream_throttle();
                if visible {
                    super::session_cache::remember(s);
                }
                Step::Applied
            }
            Event::Failed if content_lane => {
                connection::handle_content_failed(s);
                Step::Applied
            }
            event @ (Event::AuthenticationRequired(..) | Event::Failed) => {
                connection::handle_auth_or_failed(s, event)
            }
        };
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
        composer::acknowledge(s, &attempted, outcome);
        std::mem::take(&mut s.composer.restored);
        app_workspace::capture(s);
        s.revision += 1;
        changed = true;
    }
    if connection::handle_incoming_closed(s) {
        changed = true;
    }
    if let Some(reader) = &mut s.reader
        && reader.provisional_expired()
    {
        (s.messages, s.can_older) = reader.expire_preview();
        s.transcript_display.note_session_candidates_changed();
        s.transcript_display
            .reading_mut()
            .note_content_layout_change();
        crate::timeline::structure_changed(s);
        s.revision += 1;
        changed = true;
    }
    let upgrading_unhydrated = s
        .reader
        .as_ref()
        .is_some_and(chat::reader::Reader::has_unhydrated_preview);
    if visible
        && (s.messages.is_empty() || upgrading_unhydrated)
        && let Some(backend) = s.transcript_display.messages.backend().cloned()
        && let Some((mut rows, has_older)) = {
            let mut reader = s.reader.take();
            let taken = reader.as_mut().and_then(|reader| {
                reader.take_fast_tail(&backend, |rows| {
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
        if upgrading_unhydrated && !s.messages.is_empty() {
            let previous_rows = std::mem::take(&mut s.messages);
            let unchanged = sync::reuse_unchanged_rows(&previous_rows, &mut rows);
            if !unchanged {
                chat::reader::preserve_anchor_on_displacement(s, &previous_rows, &rows);
            }
        }
        s.can_older = has_older;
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
    let upgrading_fast_tail = s
        .reader
        .as_ref()
        .is_some_and(chat::reader::Reader::has_fast_tail_preview);
    let upgrading_unhydrated = s
        .reader
        .as_ref()
        .is_some_and(chat::reader::Reader::has_unhydrated_preview);
    let upgrading_preview = upgrading_fast_tail || upgrading_unhydrated;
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
    if super::tools::children::Children::poll_and_promote(s)
        | s.transcript_display.pictures.poll_in_view(
            &s.reads,
            &s.wake,
            &s.transcript_display.tool_clock,
            s.tool_diff_preferences.history_bounds.get(),
        )
        | super::receipts::Receipts::poll(s, visible)
    {
        s.revision += 1;
        changed = true;
    }
    changed |= chat::reader::settle_discarded_inbox(s);
    (
        changed | super::usage::family::Totals::poll(s),
        session_deleted,
        !drained,
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::confirms_prompt;
    use crate::{backend::Backend, transport::Event};
    use codenomad_client::history::Page;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn page_with(id: &str, role: &str) -> Page {
        let row = if role == "shell" {
            crate::history::decode_message(&json!({
                "id": id,
                "type": "shell",
                "command": "echo ok"
            }))
        } else {
            crate::history::decode_message(&json!({
                "id": id,
                "type": role,
                "text": "hello"
            }))
        }
        .unwrap()
        .into();
        Page {
            rows: vec![row],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        }
    }

    #[test]
    fn confirms_prompt_handles_guarded_reader_sync_and_authoritative_reader_navigation() {
        crate::platform::block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/", listener.local_addr().unwrap());
            let (drop_tx, drop_rx) = codenomad_client::bounded::<()>(1);
            let server = tokio::spawn(async move {
                let drop_rx = std::sync::Arc::new(tokio::sync::Mutex::new(Some(drop_rx)));
                while let Ok((mut stream, _)) = listener.accept().await {
                    let drop_rx = drop_rx.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let first = req.lines().next().unwrap_or_default();
                        if first.starts_with("GET /api/events") {
                            let _ = stream
                                .write_all(
                                    concat!(
                                        "HTTP/1.1 200 OK\r\n",
                                        "Content-Type: text/event-stream\r\n",
                                        "Cache-Control: no-cache\r\n\r\n",
                                        "data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws-1\",\"status\":\"connected\"}\n\n",
                                        "data: {\"type\":\"instance.event\",\"instanceId\":\"ws-1\",\"event\":{\"type\":\"server.connected\"}}\n\n",
                                    )
                                    .as_bytes(),
                                )
                                .await;
                            let _ = stream.flush().await;
                            if let Some(rx) = drop_rx.lock().await.take() {
                                let _ = rx.recv().await;
                            }
                            drop(stream);
                        } else if first.starts_with("GET /api/meta") {
                            let body = r#"{"apiContract":1,"serverId":"test"}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                        } else {
                            let body = r#"{"data":{"id":"ses-1"}}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                        }
                    });
                }
            });

            let mut backend = Backend::unauthenticated(&base).unwrap();
            backend.workspace = "ws-1".into();
            backend.session = "ses-1".into();
            let (out, _events) = codenomad_client::bounded(64);
            let (_commands, input) = codenomad_client::bounded(4);
            let run = tokio::spawn(crate::transport::run_backend(
                backend.clone(),
                out,
                input,
                std::sync::Arc::new(|| {}),
            ));

            // Wait until the live SSE hub attaches a watcher so WindowFence::is_current() is true.
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            let (current, window) = loop {
                let current = backend.history_fence();
                let window = current.prefetched_window_fence();
                if current.is_current() && window.is_current() {
                    break (current, window);
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "live SSE stream did not arm WindowFence in time"
                );
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            };

            assert!(confirms_prompt(
                &Event::GuardedReaderSync {
                    page: page_with("msg_1", "user"),
                    version: 1,
                    fence: window.clone(),
                },
                "msg_1",
                "user",
            ));
            assert!(confirms_prompt(
                &Event::GuardedReaderSync {
                    page: page_with("sh_1", "shell"),
                    version: 1,
                    fence: window.clone(),
                },
                "sh_1",
                "shell",
            ));
            assert!(confirms_prompt(
                &Event::ReaderNavigation {
                    page: page_with("msg_2", "user"),
                    version: 2,
                    fence: current.clone(),
                    preview: false,
                },
                "msg_2",
                "user",
            ));
            // Preview navigation must not confirm a prompt.
            assert!(!confirms_prompt(
                &Event::ReaderNavigation {
                    page: page_with("msg_2", "user"),
                    version: 2,
                    fence: current.clone(),
                    preview: true,
                },
                "msg_2",
                "user",
            ));

            // Dropping the SSE stream invalidates both fences; stale sync/navigation must not confirm.
            let _ = drop_tx.send(()).await;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            while current.is_current() || window.is_current() {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "stream drop did not invalidate history and window fences"
                );
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(!confirms_prompt(
                &Event::GuardedReaderSync {
                    page: page_with("msg_1", "user"),
                    version: 1,
                    fence: window,
                },
                "msg_1",
                "user",
            ));
            assert!(!confirms_prompt(
                &Event::ReaderNavigation {
                    page: page_with("msg_2", "user"),
                    version: 2,
                    fence: current,
                    preview: false,
                },
                "msg_2",
                "user",
            ));
            run.abort();
            server.abort();
        });
    }

    #[test]
    fn budget_exhausted_poll_schedules_immediate_wake_to_drain_remaining_tail() {
        use codenomad_client::content::TextEvent;
        use rune::{Env, Runtime};

        let mut s = crate::init();
        s.show_chat();
        s.phase = crate::Phase::Streaming;
        let row: crate::history::Row = crate::history::decode_message(&json!({
            "id": "m_tail",
            "type": "assistant",
            "time": { "created": 1 },
            "content": [{ "type": "text", "text": "" }]
        }))
        .unwrap()
        .into();
        s.messages = vec![row];
        let (tx_in, rx_in) = codenomad_client::bounded(128);
        s.incoming = Some(rx_in);

        // Queue 70 text deltas so the first 64-event window poll hits its budget.
        for i in 0..70 {
            tx_in
                .try_send(Event::Text(
                    "m_tail".into(),
                    TextEvent::Delta {
                        ordinal: Some(0),
                        text: format!("[{i}]"),
                    },
                ))
                .unwrap();
        }

        // Direct poll_chat_for_window reports has_more == true on budget exhaustion.
        let mut s_direct = crate::init();
        s_direct.show_chat();
        s_direct.phase = crate::Phase::Streaming;
        s_direct.messages = s.messages.clone();
        let (tx_direct, rx_direct) = codenomad_client::bounded(128);
        s_direct.incoming = Some(rx_direct);
        for i in 0..70 {
            tx_direct
                .try_send(Event::Text(
                    "m_tail".into(),
                    TextEvent::Delta {
                        ordinal: Some(0),
                        text: format!("[{i}]"),
                    },
                ))
                .unwrap();
        }
        let first = super::poll_chat_for_window(&mut s_direct, 64, false, 1.0);
        assert!(
            first.has_more,
            "hitting the 64-event budget must set has_more"
        );
        let second = super::poll_chat_for_window(&mut s_direct, 64, false, 1.5);
        assert!(
            !second.has_more,
            "draining the remaining 6 events must clear has_more"
        );
        assert!(s_direct.messages[0].body.contains("[69]"));

        // End-to-end via crate::poll: budget exhaustion schedules an immediate wake on Tx so
        // the remaining 6 tail deltas are not stranded until the next user interaction.
        let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(false, 1.0));
        rt.poll = Some(crate::poll);
        rt.frame(1.0);
        assert!(
            !rt.state.messages[0].body.contains("[69]"),
            "first 64-event poll stops before event 69"
        );
        assert!(
            rt.wake_deadline().is_some(),
            "budget-exhausted poll must schedule an immediate wake via tx.wake_after(Duration::ZERO)"
        );
        rt.frame(0.02);
        assert!(
            rt.state.messages[0].body.contains("[69]"),
            "follow-up poll drains the remaining tail events"
        );
    }
}
