#[cfg(target_arch = "wasm32")]
use crate::platform;
use crate::{
    Phase, State, agent, chat, composer, content, git, settings,
    transport::{self, Event},
    workspace,
};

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

fn defer_prompt_receipt(s: &State, attempted: &str, outcome: &transport::PromptOutcome) -> bool {
    s.composer.pending_prompt_id() == Some(attempted)
        && match outcome {
            transport::PromptOutcome::Rejected => true,
            transport::PromptOutcome::Confirmed(id) => id != attempted,
            transport::PromptOutcome::Unconfirmed => false,
        }
}

pub(crate) fn poll_chat(s: &mut State, limit: usize) -> bool {
    let (changed, deleted) = drain_chat(s, limit, true, true, false, None);
    if deleted {
        workspace::note_session_deleted(s);
    }
    changed
}

pub(crate) fn poll_hidden_chat(
    s: &mut State,
    limit: usize,
    active_has_stream: bool,
) -> (bool, bool) {
    drain_chat(s, limit, false, !active_has_stream, false, None)
}

pub(crate) fn poll_chat_for_window(
    s: &mut State,
    limit: usize,
    defer_reader_sync: bool,
    clock: f64,
) -> bool {
    let (changed, deleted) = drain_chat(s, limit, true, true, defer_reader_sync, Some(clock));
    if deleted {
        workspace::note_session_deleted(s);
    }
    changed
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
                }),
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
) -> (bool, bool) {
    let mut changed = false;
    if !crate::launcher::selection_pending(s) {
        if let Some(reader) = &mut s.reader {
            reader.resume_after_selection();
        }
        crate::timeline::resume_after_selection(s);
    }
    if let Some(active) = crate::workspace::active_session(s).map(str::to_owned) {
        let mut descendants = std::collections::HashSet::new();
        let mut queue = std::collections::VecDeque::from([active]);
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
    }
    let mut drained = false;
    for _ in 0..limit {
        let observation = s.incoming.as_ref().and_then(|r| r.try_recv().ok());
        let content = observation.is_none();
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
        match event {
            Event::Connected(backend) => {
                s.renew_scope();
                s.conversation_client_id = Some(backend.client_id.clone());
                s.conversation_stream_connected = false;
                s.status_permissions.bind(&backend);
                s.status_services.bind(&backend);
                s.panel_scripts.bind(Some(&backend));
                s.status_usage.bind(&backend);
                s.transcript_display.children.bind(backend.clone());
                s.transcript_display.usage_family.bind(backend.clone());
                s.transcript_display.pictures.bind(backend.clone());
                s.transcript_display.receipts.bind(backend.clone());
                s.transcript_display.messages.bind(backend.clone());
                s.transcript_display.queue.bind(backend.clone());
                s.attachments.bind(backend.clone());
                s.composer.picker.bind(backend.clone());
                git::connected(s, &backend);
                if affects_preferences {
                    settings::connected(s, &backend);
                }
                workspace::restore_files_mode(s);
                if s.agent.is_none() {
                    let mut ui = agent::Ui::new(agent::start(backend.clone(), s.wake.clone()));
                    if let Some((drafts, reasons)) = s.saved_form_drafts.take(
                        &backend.base,
                        &backend.workspace,
                        &backend.session,
                    ) {
                        ui.restore_saved_drafts(drafts, reasons);
                    }
                    s.agent = Some(ui);
                }
                if let Some(pending) = s.pending_mission_question.take()
                    && pending.0 == backend.client_id
                    && pending.1 == s.notifications.navigation_ticket()
                    && pending.2.session_id == backend.session
                    && let Some(agent) = &mut s.agent
                {
                    agent.reveal_mission_question(pending.2);
                }
            }
            Event::AgentHint(catalog) => {
                if catalog {
                    if let Some(reader) = &mut s.reader {
                        reader.pending_placement = false;
                    }
                    if s.history_detached {
                        s.stream_offline = false;
                    }
                    if s.reader
                        .as_ref()
                        .is_some_and(chat::reader::Reader::provisional)
                        && !s.messages.is_empty()
                    {
                        crate::timeline::first_window_visible(s);
                    }
                    let newly_connected = !s.conversation_stream_connected;
                    s.conversation_stream_connected = true;
                    #[cfg(target_arch = "wasm32")]
                    platform::pairing::observe_conversation_authenticated(s, newly_connected);
                    if newly_connected && !s.loading_from_connected_workspace {
                        s.panel_scripts.revalidate();
                    }
                    s.transcript_display.messages.refresh();
                    s.status_permissions.online(true);
                    s.status_services.online(true);
                    workspace::mission_event(s, None);
                    s.transcript_display.receipts.reconnect();
                    s.transcript_display.pictures.retry_interrupted_in_view(
                        &s.transcript_display.tool_clock,
                        s.tool_diff_preferences.history_bounds.get(),
                    );
                    s.transcript_display.usage_family.refresh();
                    s.composer.picker.reconnect_commands(&s.reads, &s.wake);
                    s.composer.picker.mentions_changed(&s.reads, &s.wake);
                    git::online(s, true);
                }
                if catalog && let Some(files) = &mut s.files {
                    files.online(true);
                }
                if let Some(a) = s.agent.as_mut()
                    && !a.is_scope_missing()
                {
                    if catalog {
                        a.stream_opened();
                    } else {
                        a.refresh(false);
                    }
                }
            }
            Event::UpstreamReady => {
                if let Some(reader) = &mut s.reader {
                    reader.stream_reconnected();
                }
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
            }
            Event::ExternalRequestResolved { form, id } => {
                if let Some(a) = s.agent.as_mut() {
                    a.resolve_external_request(form, &id);
                }
            }
            Event::SessionUsage(usage) => {
                if let Some(agent) = &mut s.agent {
                    agent.observe_usage(usage);
                }
            }
            Event::FamilyUsage(change) => {
                if !s.transcript_display.usage_family.event(change) {
                    continue;
                }
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::CommandsChanged) => {
                s.composer.picker.commands_changed(&s.reads, &s.wake);
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::MentionsChanged) => {
                s.composer.picker.mentions_changed(&s.reads, &s.wake);
            }
            Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::PermissionModeChanged { root },
            ) => {
                s.status_permissions.invalidate(root.as_deref());
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::PluginsChanged {
                directory,
                ..
            }) => {
                s.status_services.invalidate_plugins(directory.as_deref());
            }
            Event::Workspace(
                event @ (codenomad_client::transport::WorkspaceEvent::IntegrationsChanged {
                    ..
                }
                | codenomad_client::transport::WorkspaceEvent::SessionGoalChanged { .. }
                | codenomad_client::transport::WorkspaceEvent::IntegrationCatalogChanged {
                    ..
                }),
            ) => {
                s.status_services.event(&event);
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::McpStatusChanged {
                ..
            }) => {
                s.status_services.invalidate_mcp();
            }
            Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::ServicesConfigChanged { .. },
            ) => {
                s.status_services.invalidate_plugins(None);
                s.status_services.invalidate_mcp();
            }
            Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::ComposerCataloguesChanged,
            ) => {
                s.composer.picker.commands_changed(&s.reads, &s.wake);
                s.composer.picker.mentions_changed(&s.reads, &s.wake);
            }
            Event::ObservedRunning { running, version } => {
                if let Some(reader) = &mut s.reader {
                    reader.observed_running(running, version, s.phase.running());
                }
                if let Phase::StreamDisconnected { running: prev } = &mut s.phase {
                    if running
                        || s.reader
                            .as_ref()
                            .is_none_or(chat::reader::Reader::independent_status)
                    {
                        *prev = running;
                    }
                } else if !s.phase.reconnecting()
                    && s.phase != Phase::Failed
                    && (running
                        || s.reader
                            .as_ref()
                            .is_none_or(chat::reader::Reader::independent_status))
                {
                    s.phase = if running {
                        Phase::Streaming
                    } else {
                        Phase::Ready
                    };
                }
                if let Some(agent) = &mut s.agent {
                    agent.observe_running(running);
                }
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::SessionRequest {
                form,
                id,
            }) => {
                let local_attention = !uses_workspace_attention(s);
                if let Some(agent) = &mut s.agent {
                    if local_attention {
                        agent.notice_request(form, id);
                    } else if form {
                        agent.refresh_forms();
                    } else {
                        agent.refresh_permissions();
                    }
                }
            }
            Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::SessionRequestResolved { form, id },
            ) => {
                let local_attention = !uses_workspace_attention(s);
                if let Some(agent) = &mut s.agent {
                    if local_attention {
                        agent.resolve_request(form, &id);
                    } else {
                        agent.refresh_settled_request(form, &id);
                    }
                }
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::SessionExecution {
                notice,
            }) => {
                if !uses_workspace_attention(s)
                    && let Some(agent) = &mut s.agent
                {
                    let verify = notice.is_some();
                    agent.attention.execution(notice);
                    if verify {
                        agent.refresh_session(false);
                    }
                }
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::SessionCompacted {
                id,
            }) => {
                if !uses_workspace_attention(s)
                    && let Some(agent) = &mut s.agent
                {
                    agent.attention.compacted(id);
                    agent.refresh_session(false);
                }
            }
            Event::Workspace(
                event @ codenomad_client::transport::WorkspaceEvent::OpenCodeNotice { .. },
            ) => {
                if !uses_workspace_attention(s) {
                    crate::shell::notifications::relay_notice(s, event);
                }
            }
            Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::PermissionReceiptsChanged { message },
            ) => {
                s.transcript_display.receipts.invalidate(message);
                continue;
            }
            Event::ProviderUsageWatch(watch) => s.status_usage.watch(watch),
            Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::ProviderUsageRefresh(directory),
            ) => {
                s.status_usage.refresh(directory.as_deref());
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::TemporaryChanged {
                folders,
            }) => {
                s.temporary.queue_temporary_folders(folders);
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::SidecarUpdated(
                sidecar,
            )) => {
                let owner = s
                    .transcript_display
                    .messages
                    .backend()
                    .map(|b| b.client_id.clone())
                    .or_else(|| crate::preview::active_backend(s).map(|b| b.client_id));
                crate::preview::on_sidecar_updated(s, owner.as_deref(), &sidecar);
                settings::apply_sidecar_event(
                    s,
                    owner.as_deref(),
                    codenomad_client::transport::WorkspaceEvent::SidecarUpdated(sidecar),
                );
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::SidecarRemoved {
                id,
            }) => {
                let owner = s
                    .transcript_display
                    .messages
                    .backend()
                    .map(|b| b.client_id.clone())
                    .or_else(|| crate::preview::active_backend(s).map(|b| b.client_id));
                crate::preview::on_sidecar_removed(s, owner.as_deref(), &id);
                settings::apply_sidecar_event(
                    s,
                    owner.as_deref(),
                    codenomad_client::transport::WorkspaceEvent::SidecarRemoved { id },
                );
            }
            Event::Workspace(codenomad_client::transport::WorkspaceEvent::PanelScriptsChanged) => {
                s.panel_scripts.revalidate();
                continue;
            }
            Event::Workspace(event) => {
                if let codenomad_client::transport::WorkspaceEvent::Stopped {
                    workspace_id,
                    deleted,
                    temporary_retained,
                } = &event
                {
                    s.session_snapshots.remove_workspace(workspace_id);
                    s.saved_form_drafts.remove_workspace(workspace_id);
                    s.temporary
                        .queue_stopped(workspace_id.clone(), *deleted, *temporary_retained);
                }
                if let codenomad_client::transport::WorkspaceEvent::SessionMoved {
                    workspace_id,
                    session_id,
                } = &event
                {
                    s.session_snapshots.remove_session(workspace_id, session_id);
                    s.loading_from_connected_workspace = false;
                    s.composer.clear_optimistic(None);
                    s.status_permissions.online(false);
                    s.status_services.location_moved();
                    s.status_usage.disconnect();
                    chat::reader::suspend(s);
                    if let Some(reader) = &mut s.reader {
                        reader.revoke_prefetch();
                    }
                    s.composer.picker.set_attachments_supported(false);
                    s.attachments.cancel();
                    s.transcript_display.queue.clear();
                    s.messages.clear();
                    s.history_detached = false;
                    s.can_older = false;
                    s.phase = Phase::Reconnecting;
                    if let Some(agent) = &mut s.agent {
                        agent.attention.disconnected();
                    }
                    if crate::workspace::active_session(s) == Some(session_id.as_str())
                        && let Some(l) = s.screen.launcher_mut()
                    {
                        l.rebind_after_send = Some(session_id.clone());
                    }
                } else if matches!(
                    event,
                    codenomad_client::transport::WorkspaceEvent::Stopped { .. }
                ) {
                    s.stream_offline = true;
                    s.status_permissions.online(false);
                    s.status_usage.disconnect();
                    suspend_preserving_page_retry(s);
                    if let Some(reader) = &mut s.reader {
                        if reader.provisional() {
                            (s.messages, s.can_older) = reader.expire_preview();
                        }
                    }
                    s.composer.picker.set_attachments_supported(false);
                    s.attachments.cancel();
                    s.phase = Phase::Failed;
                    if let Some(agent) = &mut s.agent {
                        agent.online = false;
                        agent.attention.disconnected();
                    }
                }
                if let codenomad_client::transport::WorkspaceEvent::Stopped { workspace_id, .. } =
                    &event
                    && let Some(agent) = &mut s.agent
                {
                    agent.workspace_stopped(workspace_id);
                }
                workspace::mission_event(s, Some(&event));
                git::event(s, &event);
                if let Some(files) = &mut s.files {
                    files.event(event);
                }
            }
            Event::Preferences(owner) => {
                let newly_connected = !s.conversation_stream_connected;
                s.conversation_stream_connected = true;
                #[cfg(target_arch = "wasm32")]
                if newly_connected {
                    platform::pairing::observe_conversation_authenticated(s, true);
                }
                #[cfg(not(target_arch = "wasm32"))]
                let _ = newly_connected;
                settings::invalidate(s, owner);
            }
            Event::InitialWindowPreview {
                rows,
                can_older,
                boundary,
            } => {
                if visible && install_initial_preview(s, rows, can_older, boundary) {
                    changed = true;
                }
                continue;
            }
            event @ (Event::Sync(_)
            | Event::ReaderSync { .. }
            | Event::GuardedReaderSync { .. }) => {
                let (page, reader_version, admitted_fence) = match event {
                    Event::Sync(page) => (page, None, None),
                    Event::ReaderSync { page, version } => (page, Some(version), None),
                    Event::GuardedReaderSync {
                        page,
                        version,
                        fence,
                    } => {
                        if !fence.is_current() {
                            if visible
                                && !page.rows.is_empty()
                                && install_initial_preview(
                                    s,
                                    page.rows,
                                    page.older.is_some(),
                                    fence.boundary(),
                                )
                            {
                                changed = true;
                            }
                            if let Some(reader) = &mut s.reader {
                                reader.refresh_stale_initial_window();
                            }
                            continue;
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
                    _ => continue,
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
                    chat::reader::Reconcile::Refetch => {
                        s.revision += 1;
                        changed = true;
                        continue;
                    }
                    chat::reader::Reconcile::Keep => None,
                    chat::reader::Reconcile::FallbackBookmark(bookmark) => Some(bookmark),
                };
                let sync_undo = if let Some(version) = reader_version
                    && !s.messages.is_empty()
                    && s.reader
                        .as_ref()
                        .is_some_and(|reader| reader.is_resuming() && !reader.provisional())
                {
                    let authoritative_first =
                        s.messages.iter().find(|r| !s.composer.is_optimistic(&r.id));
                    let authoritative_last = s
                        .messages
                        .iter()
                        .rfind(|r| !s.composer.is_optimistic(&r.id));
                    let trimmed_older = page.older.is_some()
                        && authoritative_first
                            .is_some_and(|first| !page.rows.iter().any(|r| r.id == first.id));
                    let trimmed_newer = page.newer.is_some()
                        && authoritative_last
                            .is_some_and(|last| !page.rows.iter().any(|r| r.id == last.id));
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
                    reader.sync_activity(stale_activity);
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
                    && (!a.online || a.running != page.running)
                {
                    a.online = true;
                    if !s.composer.picker.commands_settled() {
                        s.composer.picker.refresh_commands(&s.reads, &s.wake);
                    }
                    a.refresh(false);
                }
                s.composer.clear_optimistic(None);
                let previous_rows = if !had_sync_undo {
                    std::mem::take(&mut s.messages)
                } else {
                    Vec::new()
                };
                if !previous_rows.is_empty() {
                    chat::reader::preserve_anchor_on_displacement(s, &previous_rows, &page.rows);
                }
                s.messages = page.rows;
                chat::queue::prune_committed(s);
                s.history_detached = s.reader.is_some() && page.newer.is_some();
                crate::timeline::restore_search(s);
                crate::timeline::restore_locked_marker(s);
                if s.history_detached {
                    s.transcript_display.tool_clock.pause();
                } else {
                    s.transcript_display.tool_clock.resume();
                }
                composer::reconcile(s);
                s.can_older = page.older.is_some();
                // An earlier snapshot may already have been queued before the gesture.
                // The page offer or its cancellation alone settles that gesture.
                if s.transcript_display.timeline.paging.is_none() {
                    s.paging = false;
                    let keep_retry = matches!(
                        s.transcript_display.timeline.page_retry,
                        Some(
                            crate::transport::HistoryEdge::Before
                                | crate::transport::HistoryEdge::Oldest
                        ) if page.older.is_some()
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
                    s.reader.as_ref().is_some_and(|reader| {
                        !reader.independent_status() || reader.running() == Some(true)
                    })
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
                    super::session_cache::remember(s);
                }
            }
            Event::Older(page) => chat::reader::install_page(s, page, None),
            Event::PageOffered {
                page,
                admit,
                cancelled,
            } => {
                if let Some(edge) = chat::reader::admit_page(s, &cancelled, || admit.accept()) {
                    chat::reader::install_page(s, page, Some(edge));
                }
            }
            Event::Reconnecting | Event::ConnectionLost => {
                s.panel_scripts.forget_pending();
                let stream_lost = matches!(event, Event::ConnectionLost);
                s.loading_from_connected_workspace = false;
                let keep_stream_authority = matches!(
                    s.phase,
                    Phase::Ready | Phase::Streaming | Phase::StreamDisconnected { .. }
                );
                s.stream_offline = true;
                if stream_lost {
                    s.conversation_stream_connected = false;
                }
                workspace::suspend_mission_briefing(s);
                s.transcript_display.messages.offline();
                s.transcript_display.queue.offline();
                s.transcript_display.tool_clock.pause();
                s.status_permissions.online(false);
                s.status_services.online(false);
                if !stream_lost && !keep_stream_authority {
                    s.composer.picker.set_attachments_supported(false);
                }
                chat::reader::reconnecting(s, stream_lost);
                #[cfg(target_arch = "wasm32")]
                if stream_lost && !platform::pairing::required(s) {
                    platform::pairing::observe(s);
                }
                git::online(s, false);
                if let Some(files) = &mut s.files {
                    files.online(false);
                }
                if !s.history_detached && s.phase != Phase::Failed {
                    s.phase = match &s.phase {
                        Phase::Ready => Phase::StreamDisconnected { running: false },
                        Phase::Streaming => Phase::StreamDisconnected { running: true },
                        Phase::StreamDisconnected { running } => {
                            Phase::StreamDisconnected { running: *running }
                        }
                        _ => Phase::Reconnecting,
                    };
                }
                s.attachments.offline();
                if let Some(a) = s.agent.as_mut() {
                    a.online = false;
                    a.attention.disconnected();
                }
            }
            Event::PagingFailed => {
                chat::reader::cancel_page(s);
                s.paging = false;
                s.history_error = true;
            }
            Event::RevertChanged => {
                super::session_cache::invalidate_current(s);
                if let Some(reader) = &mut s.reader
                    && (reader.resuming_oldest() || reader.resuming_latest())
                {
                    reader.restart_resume();
                }
                if let Some(reader) = &mut s.reader
                    && reader.provisional()
                {
                    (s.messages, s.can_older) = reader.expire_preview();
                    s.transcript_display
                        .reading_mut()
                        .note_content_layout_change();
                    crate::timeline::structure_changed(s);
                }
                s.transcript_display.messages.invalidate_boundary();
            }
            Event::PageFailed(cancelled) => {
                chat::reader::admit_page(s, &cancelled, || false);
            }
            Event::Anchor {
                ticket,
                page,
                admit,
            } => {
                crate::timeline::admit(s, ticket, page, admit);
            }
            Event::AnchorFailed(ticket) => crate::timeline::failed(s, ticket),
            Event::ReaderNavigation { .. } => continue,
            Event::HistoryInvalidated | Event::SessionDeleted => {
                if matches!(event, Event::SessionDeleted) {
                    session_deleted = true;
                }
                super::session_cache::invalidate_current(s);
                if let Some((_, ws, ses)) = s
                    .transcript_display
                    .scope()
                    .map(|(b, w, s)| (b.to_owned(), w.to_owned(), s.to_owned()))
                {
                    s.saved_form_drafts.remove_session(&ws, &ses);
                }
                s.loading_from_connected_workspace = false;
                s.transcript_display.messages.invalidate_boundary();
                chat::reader::cancel_page(s);
                s.history_error = false;
                s.transcript_display.receipts.clear();
                s.transcript_display.children.clear();
                s.transcript_display.tool_clock.reset();
                s.transcript_display.pictures.clear();
                if let Some(reader) = &mut s.reader {
                    reader.revoke_prefetch();
                }
                chat::reader::invalidate(s);
                s.composer.picker.set_attachments_supported(false);
                s.attachments.cancel();
                s.composer.clear_optimistic(None);
                s.transcript_display.queue.clear();
                s.messages.clear();
                s.history_detached = false;
                s.can_older = false;
                s.paging = false;
                s.phase = Phase::Reconnecting;
            }
            Event::WorkspaceMissing => {
                s.stream_offline = true;
                s.loading_from_connected_workspace = false;
                s.conversation_stream_connected = false;
                s.transcript_display.receipts.clear();
                s.status_permissions.online(false);
                s.status_services.online(false);
                s.status_usage.disconnect();
                if let Some(a) = s.agent.as_mut() {
                    a.mark_scope_missing();
                }
                s.transcript_display.children.clear();
                s.transcript_display.tool_clock.reset();
                s.transcript_display.pictures.clear();
                s.transcript_display.queue.clear();
                s.transcript_display.usage_family.close();
                #[cfg(target_arch = "wasm32")]
                {
                    s.phase = Phase::WorkspaceMissing;
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    s.phase = Phase::Failed;
                }
            }
            Event::History(messages) => {
                s.composer.clear_optimistic(None);
                s.transcript_display.tool_clock.resume();
                s.conversation_stream_connected = true;
                if let Some(reader) = &mut s.reader {
                    reader.clear_sync_undo();
                }
                s.messages = messages;
                chat::queue::prune_committed(s);
                s.transcript_display
                    .reading_mut()
                    .note_content_layout_change();
                composer::reconcile(s);
                s.phase = Phase::Ready;
                s.loading_from_connected_workspace = false;
                s.stream_offline = false;
            }
            Event::Message(m) => {
                s.composer.clear_optimistic(Some(&m.id));
                if let Some(reader) = &mut s.reader {
                    reader.clear_sync_undo();
                }
                if let Some(existing) = s
                    .messages
                    .iter_mut()
                    .rev()
                    .find(|existing| existing.id == m.id)
                {
                    *existing = m.into();
                } else {
                    s.messages.push(m.into());
                }
                chat::queue::prune_committed(s);
                s.transcript_display
                    .reading_mut()
                    .note_content_layout_change();
                composer::reconcile(s);
            }
            Event::Inbox {
                items,
                authoritative,
                fence,
            } => {
                if authoritative && let Some(backend) = s.transcript_display.messages.backend() {
                    for item in &items {
                        if let Some(created) = item.created.filter(|ms| *ms > 0) {
                            backend.record_message_created_if_absent(&item.id, created);
                        }
                    }
                }
                if !authoritative || !chat::queue::receive_authoritative(s, items, fence) {
                    continue;
                }
            }
            Event::InboxDelta(delta) => {
                let mut local_changed = false;
                match &delta {
                    codenomad_client::inbox::InboxDelta::Upsert(item) => {
                        if let (Some(backend), Some(created)) = (
                            s.transcript_display.messages.backend(),
                            item.created.filter(|ms| *ms > 0),
                        ) {
                            backend.record_message_created_if_absent(&item.id, created);
                        }
                        local_changed |= composer::confirm_unconfirmed_id(s, &item.id);
                        if s.composer.is_optimistic(&item.id) {
                            s.composer.clear_optimistic(Some(&item.id));
                            if let Some(index) =
                                s.messages.iter().rposition(|row| row.id == item.id)
                            {
                                s.messages.remove(index);
                                s.revision += 1;
                                local_changed = true;
                            }
                        } else if s.messages.iter().rev().any(|row| row.id == item.id) {
                            changed |= local_changed;
                            continue;
                        }
                    }
                    codenomad_client::inbox::InboxDelta::Delivery { id, .. } => {
                        local_changed |= composer::confirm_unconfirmed_id(s, id);
                    }
                    codenomad_client::inbox::InboxDelta::Removed(id) => {
                        local_changed |= composer::confirm_unconfirmed_id(s, id);
                        if s.composer.is_optimistic(id) {
                            s.composer.clear_optimistic(Some(id));
                            if let Some(index) = s.messages.iter().rposition(|row| row.id == *id) {
                                s.messages.remove(index);
                                s.revision += 1;
                                local_changed = true;
                            }
                        }
                    }
                }
                if !visible {
                    changed |= local_changed;
                    continue;
                }
                let Some(next) = s.transcript_display.queue.preview_delta(&delta) else {
                    changed |= local_changed;
                    continue;
                };
                chat::reader::preserve_anchor_on_inbox_change(s, &next);
                let replay_replacement = s
                    .transcript_display
                    .reading()
                    .queue_replay_replacement(s.transcript_display.queue.items(), &next);
                s.transcript_display.queue.apply_preview(next);
                s.transcript_display
                    .reading_mut()
                    .note_queue_layout_change(replay_replacement);
                composer::reconcile(s);
            }
            Event::InboxFailed => {
                s.transcript_display.queue.failed();
            }
            Event::PromptAcknowledged { attempted, outcome } => {
                let pending = s
                    .composer
                    .outgoing_attempt()
                    .is_some_and(|(id, _)| id == attempted);
                if defer_prompt_receipt(s, &attempted, &outcome) {
                    // Settle after the reader lane has applied any already-available proof.
                    s.composer.deferred_prompt_receipt = Some((attempted, outcome));
                } else {
                    composer::acknowledge(s, &attempted, outcome);
                    if s.workspace.is_some()
                        && (std::mem::take(&mut s.composer.restored) || pending)
                    {
                        workspace::capture(s);
                    }
                }
            }
            Event::ShellObserved { id } => composer::observe_shell(s, &id),
            Event::Text(id, event) => {
                let Some(row) = s.messages.iter().rposition(|m| m.id == id) else {
                    continue;
                };
                let paints_row = visible && chat::transcript::paints_row(s, row);
                let delta_part = if let content::TextEvent::Delta { ordinal, .. } = &event {
                    let mut texts = s.messages[row]
                        .parts
                        .iter()
                        .enumerate()
                        .filter_map(|(i, p)| matches!(p, content::Part::Text(_)).then_some(i));
                    match ordinal {
                        Some(ordinal) => texts.nth(*ordinal),
                        None => texts.next_back(),
                    }
                } else {
                    None
                };
                let paints_delta = delta_part
                    .is_none_or(|part| chat::transcript::paints_part(s, row, part))
                    || s.transcript_display.timeline.excerpt_target_message() == Some(id.as_str());
                let had_error = s.history_error;
                let mut applied = false;
                let mut group_neutral = false;
                {
                    let m = &mut s.messages[row];
                    let before_parts_len = m.parts.len();
                    let before_nonempty = match &event {
                        content::TextEvent::Delta { ordinal, .. } => match ordinal {
                            Some(o) => m
                                .parts
                                .iter()
                                .filter_map(|part| match part {
                                    content::Part::Text(t) => Some(!t.text.trim().is_empty()),
                                    _ => None,
                                })
                                .nth(*o),
                            None => m.parts.iter().rev().find_map(|part| match part {
                                content::Part::Text(t) => Some(!t.text.trim().is_empty()),
                                _ => None,
                            }),
                        },
                        _ => None,
                    };
                    let new_text = matches!(&event, content::TextEvent::Delta { text, .. } if !text.trim().is_empty())
                        && m.parts
                            .iter()
                            .rev()
                            .find_map(|part| match part {
                                content::Part::Text(t) => Some(t.text.trim().is_empty()),
                                _ => None,
                            })
                            .unwrap_or(true);
                    match content::apply_text(std::sync::Arc::make_mut(m), &event) {
                        Ok(content::TextFit::Applied | content::TextFit::Settlement) => {
                            applied = true
                        }
                        Ok(content::TextFit::Repair) | Err(_) => s.history_error = true,
                        _ => {}
                    }
                    if let Some(was_nonempty) = before_nonempty
                        && m.parts.len() == before_parts_len
                        && let content::TextEvent::Delta { ordinal, .. } = &event
                    {
                        let now_nonempty = match ordinal {
                            Some(o) => m
                                .parts
                                .iter()
                                .filter_map(|part| match part {
                                    content::Part::Text(t) => Some(!t.text.trim().is_empty()),
                                    _ => None,
                                })
                                .nth(*o),
                            None => m.parts.iter().rev().find_map(|part| match part {
                                content::Part::Text(t) => Some(!t.text.trim().is_empty()),
                                _ => None,
                            }),
                        };
                        if now_nonempty == Some(was_nonempty) {
                            group_neutral = true;
                        }
                    }
                    if new_text && paints_row {
                        crate::timeline::structure_changed(s);
                    }
                }
                if let Some(reader) = &mut s.reader {
                    reader.clear_sync_undo();
                }
                if !applied || !paints_row || (group_neutral && !paints_delta) {
                    changed |= had_error != s.history_error;
                    continue;
                }
                {
                    s.transcript_display.note_in_place_row_update();
                    if group_neutral {
                        s.transcript_display.note_group_neutral_delta();
                    }
                    s.transcript_display
                        .reading_mut()
                        .note_content_layout_change();
                }
            }
            Event::Reasoning(id, event) => {
                let Some(idx) = s.messages.iter().rposition(|m| m.id == id) else {
                    continue;
                };
                let row_paints = visible && chat::transcript::paints_row(s, idx);
                let before_delta = (|| {
                    let content::ReasoningEvent::Delta { ordinal, .. } = &event else {
                        return None;
                    };
                    let row = &s.messages[idx];
                    let (part_index, state) = row.parts.iter().enumerate().rev().find_map(
                        |(index, part)| match part {
                            content::Part::Reasoning(r) if r.ordinal == *ordinal => {
                                Some((index, chat::reasoning::delta_header(r)))
                            }
                            _ => None,
                        },
                    )?;
                    Some((row.parts.len(), part_index, state))
                })();
                let structure = chat::anchors::reasoning_changed(&s.messages, &id, &event);
                content::apply_reasoning(&mut s.messages, &id, &event);
                if let Some(reader) = &mut s.reader {
                    reader.clear_sync_undo();
                }
                if !row_paints {
                    continue;
                }
                let row = &s.messages[idx];
                if let Some((before_len, part, before_state)) = before_delta
                    && row.parts.len() == before_len
                    && let Some(content::Part::Reasoning(fragment)) = row.parts.get(part)
                    && chat::reasoning::delta_header(fragment) == before_state
                {
                    if !structure
                        && !chat::transcript::reasoning_body_visible(s, idx, part)
                        && s.transcript_display.timeline.excerpt_target_message()
                            != Some(id.as_str())
                    {
                        continue;
                    }
                    s.transcript_display.note_group_neutral_delta();
                }
                s.transcript_display.note_in_place_row_update();
                s.transcript_display
                    .reading_mut()
                    .note_content_layout_change();
                if structure {
                    crate::timeline::structure_changed(s);
                }
            }
            Event::StepUsage(id, usage) => {
                let mut touched = false;
                if let Some(row) = s
                    .messages
                    .iter_mut()
                    .rev()
                    .find(|row| row.id == id && !row.completed && row.usage != Some(usage))
                {
                    touched = true;
                    std::sync::Arc::make_mut(row).usage = Some(usage);
                }
                if touched {
                    s.transcript_display.note_in_place_row_update();
                    s.transcript_display.note_group_neutral_delta();
                    s.transcript_display
                        .reading_mut()
                        .note_content_layout_change();
                    if let Some(reader) = &mut s.reader {
                        reader.clear_sync_undo();
                    }
                } else {
                    continue;
                }
            }
            Event::Tool(id, tool) => {
                let Some(index) = s.messages.iter().rposition(|row| {
                    row.id == id
                        && (!row.completed
                            || (tool.ended.is_some()
                                && row.parts.iter().any(|part| {
                                    matches!(
                                        part,
                                        content::Part::Tool(existing)
                                            if existing.id == tool.id
                                                && matches!(
                                                    existing.status.as_str(),
                                                    "streaming" | "running"
                                                )
                                    )
                                })))
                }) else {
                    continue;
                };
                let old = s.messages[index]
                    .parts
                    .iter()
                    .enumerate()
                    .find_map(|(part, content)| match content {
                        content::Part::Tool(old) if old.id == tool.id => Some((part, old)),
                        _ => None,
                    });
                let paints = visible
                    && old.is_none_or(|(part, old)| {
                        chat::tools::tool_delta_visible(s, index, part, old, &tool)
                    });
                let inserted = old.is_none();
                content::install_tool(std::sync::Arc::make_mut(&mut s.messages[index]), tool);
                if let Some(reader) = &mut s.reader {
                    reader.clear_sync_undo();
                }
                if !paints {
                    continue;
                }
                if inserted {
                    crate::timeline::structure_changed(s);
                }
                s.transcript_display.note_in_place_row_update();
                s.transcript_display
                    .reading_mut()
                    .note_content_layout_change();
            }
            Event::Done => {
                s.phase = Phase::Ready;
                if visible {
                    super::session_cache::remember(s);
                }
            }
            Event::Failed if content => {
                let mut show_outline = false;
                if let Some(reader) = &mut s.reader {
                    reader.failed();
                    if reader.has_confirmed_fallback() {
                        (s.messages, s.can_older) = reader.expire_preview();
                        s.transcript_display
                            .reading_mut()
                            .note_content_layout_change();
                        crate::timeline::structure_changed(s);
                    }
                    show_outline = s.conversation_stream_connected && s.messages.is_empty();
                }
                if show_outline {
                    crate::timeline::first_window_visible(s);
                }
                chat::reader::fail_pending_page(s);
                s.paging = false;
                s.history_error = true;
                if s.conversation_stream_connected
                    && (matches!(s.phase, Phase::Loading) || s.phase.reconnecting())
                    && let Some(agent) = &s.agent
                    && agent.online
                    && agent.known
                {
                    let running = s.reader.as_ref().and_then(chat::reader::Reader::running);
                    s.stream_offline = false;
                    s.loading_from_connected_workspace = false;
                    s.phase = if running.unwrap_or(agent.running) {
                        Phase::Streaming
                    } else {
                        Phase::Ready
                    };
                }
            }
            Event::AuthenticationRequired(..) | Event::Failed => {
                s.stream_offline = true;
                s.loading_from_connected_workspace = false;
                s.transcript_display.tool_clock.pause();
                if matches!(&event, Event::AuthenticationRequired(..)) {
                    s.conversation_stream_connected = false;
                    s.session_snapshots.clear();
                    s.saved_form_drafts.clear();
                }
                s.transcript_display.receipts.clear();
                s.transcript_display.children.clear();
                s.transcript_display.pictures.clear();
                s.transcript_display.usage_family.close();
                #[cfg(target_arch = "wasm32")]
                if !platform::pairing::required(s) {
                    platform::pairing::observe(s);
                }
                if let Event::AuthenticationRequired(auth) = event {
                    if !settings::conversation_authentication(s, auth) {
                        continue;
                    }
                    // The transport emits exact refusals for undispatched commands before auth expires.
                    // Any attempt still pending has no receipt.
                    if s.composer.deferred_prompt_receipt.is_none() {
                        composer::settle_pending(s, transport::PromptOutcome::Unconfirmed);
                    }
                }
                s.composer.picker.set_attachments_supported(false);
                s.status_permissions.online(false);
                s.status_services.online(false);
                s.status_usage.disconnect();
                suspend_preserving_page_retry(s);
                git::online(s, false);
                if let Some(files) = &mut s.files {
                    files.online(false);
                }
                s.phase = Phase::Failed;
                if let Some(a) = s.agent.as_mut() {
                    a.online = false;
                    a.attention.disconnected();
                }
            }
        }
        s.revision += 1;
        changed = true;
    }
    if drained && let Some((attempted, outcome)) = s.composer.deferred_prompt_receipt.take() {
        composer::acknowledge(s, &attempted, outcome);
        std::mem::take(&mut s.composer.restored);
        workspace::capture(s);
        s.revision += 1;
        changed = true;
    }
    if s.incoming
        .as_ref()
        .is_some_and(|receiver| receiver.is_closed() && receiver.is_empty())
    {
        let terminal_phase = matches!(s.phase, Phase::Failed) || {
            #[cfg(target_arch = "wasm32")]
            {
                matches!(s.phase, Phase::WorkspaceMissing | Phase::RestoreFailed)
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                false
            }
        };
        let needs_transition = s.conversation_stream_connected
            || !s.stream_offline
            || s.composer.pending()
            || !terminal_phase;
        s.conversation_stream_connected = false;
        if needs_transition {
            s.stream_offline = true;
            s.transcript_display.tool_clock.pause();
            if s.composer.pending() && s.composer.deferred_prompt_receipt.is_none() {
                composer::settle_pending(s, transport::PromptOutcome::Unconfirmed);
            }
            s.composer.picker.set_attachments_supported(false);
            s.status_permissions.online(false);
            s.status_usage.disconnect();
            suspend_preserving_page_retry(s);
            git::online(s, false);
            if let Some(files) = &mut s.files {
                files.online(false);
            }
            if let Some(a) = s.agent.as_mut() {
                a.online = false;
                a.attention.disconnected();
            }
            if !terminal_phase {
                s.phase = Phase::Failed;
            }
            changed = true;
        }
    }
    if let Some(reader) = &mut s.reader
        && reader.provisional_expired()
    {
        (s.messages, s.can_older) = reader.expire_preview();
        s.transcript_display
            .reading_mut()
            .note_content_layout_change();
        crate::timeline::structure_changed(s);
        s.revision += 1;
        changed = true;
    }
    if visible
        && s.messages.is_empty()
        && s.transcript_display.messages.backend().is_some()
        && let Some(page) = s
            .reader
            .as_mut()
            .and_then(chat::reader::Reader::take_prefetched)
    {
        // The broker and point read agree on placement. The live reader still owns activity,
        // attachments and settlement until its fenced sync completes.
        let (rows, can_older) = initial_viewport(s, page.rows, page.older.is_some());
        s.can_older = can_older;
        s.messages = rows;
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
    )
}

fn install_initial_preview(
    s: &mut State,
    rows: Vec<crate::history::Row>,
    can_older: bool,
    boundary: codenomad_client::backend::HistoryFence,
) -> bool {
    if !s.messages.is_empty()
        || rows.is_empty()
        || !s
            .reader
            .as_mut()
            .is_some_and(|reader| reader.mark_initial_preview(boundary))
    {
        return false;
    }
    let (rows, can_older) = initial_viewport(s, rows, can_older);
    s.messages = rows;
    s.can_older = can_older;
    s.transcript_display
        .reading_mut()
        .note_content_layout_change();
    crate::timeline::first_window_visible(s);
    s.revision += 1;
    true
}

fn initial_viewport(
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
        rows = rows.split_off(rows.len() - first_rows);
        return (rows, true);
    }
    (rows, can_older)
}

fn suspend_preserving_page_retry(s: &mut State) {
    let saved_retry = s.transcript_display.timeline.page_retry;
    let saved_history_error = s.history_error;
    let pending_edge = s
        .transcript_display
        .timeline
        .paging
        .as_ref()
        .map(|(_, edge)| *edge);
    chat::reader::suspend(s);
    if let Some(edge) = pending_edge.or(saved_retry) {
        s.transcript_display.timeline.page_retry = Some(edge);
        s.history_error = true;
    } else {
        s.history_error = saved_history_error;
    }
}

fn uses_workspace_attention(s: &State) -> bool {
    s.screen
        .launcher()
        .is_some_and(|launcher| launcher.catalogue_watch.is_some())
}
