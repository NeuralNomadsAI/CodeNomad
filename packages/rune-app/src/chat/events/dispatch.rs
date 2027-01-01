use super::{Step, connection, content, sync, workspace};
use crate::{Phase, State, chat, transport::Event};

#[derive(Clone, Copy)]
pub(super) struct DispatchContext {
    pub(super) visible: bool,
    pub(super) affects_preferences: bool,
    pub(super) content_lane: bool,
    pub(super) stale_activity: bool,
    pub(super) clock: Option<f64>,
    pub(super) workspace_attention: Option<bool>,
}

pub(super) fn normalize_navigation(
    s: &mut State,
    event: Event,
    changed: &mut bool,
) -> Option<Event> {
    match event {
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
                            *changed = true;
                        }
                    } else if s.messages.is_empty() && reader.preview_initial(fence, &page) {
                        s.can_older = page.older.is_some();
                        s.messages = page.rows;
                        s.transcript_display.note_session_candidates_changed();
                        crate::timeline::first_window_visible(s);
                        s.revision += 1;
                        *changed = true;
                    }
                }
                return None;
            }
            Some(Event::ReaderSync { page, version })
        }
        Event::ReaderNavigation { preview, fence, .. } => {
            if !preview
                && fence.placement_current()
                && let Some(reader) = &mut s.reader
                && (reader.resuming_oldest() || reader.resuming_latest())
            {
                reader.restart_resume();
            }
            None
        }
        event => Some(event),
    }
}

pub(super) fn dispatch_event(
    s: &mut State,
    event: Event,
    ctx: DispatchContext,
    session_deleted: &mut bool,
) -> Step {
    match event {
        Event::Connected(backend) => {
            connection::handle_connected(s, backend, ctx.affects_preferences);
            Step::Applied
        }
        Event::AgentHint(catalog) => {
            connection::handle_agent_hint(s, catalog);
            Step::Applied
        }
        Event::UpstreamReady => {
            if let Some(reader) = &mut s.reader {
                reader.stream_reconnected();
                if s.messages.is_empty()
                    && let Some(backend) = s.transcript_display.messages.backend()
                {
                    reader.read_last_messages_on_reconnect(backend, &s.wake);
                }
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
                    codenomad_client::transport::AgentLane::Permissions => a.refresh_permissions(),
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
        Event::Workspace(event) => workspace::handle_workspace(s, event, ctx.workspace_attention),
        Event::Preferences(owner) => {
            connection::handle_preferences(s, owner);
            Step::Applied
        }
        Event::InitialWindowPreview {
            rows,
            can_older,
            boundary,
        } => {
            if ctx.visible && sync::install_initial_preview(s, rows, can_older, boundary) {
                Step::SkipChanged
            } else {
                Step::Skip
            }
        }
        event @ (Event::Sync(_) | Event::ReaderSync { .. } | Event::GuardedReaderSync { .. }) => {
            sync::handle_sync(s, event, ctx.visible, ctx.stale_activity, ctx.clock)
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
        Event::OlderBackfillOffered {
            page,
            admit,
            cancelled,
        } => {
            if chat::reader::admit_backfill(s, &cancelled, || admit.accept()) {
                chat::reader::install_backfill_older(s, page);
            }
            Step::Applied
        }
        Event::OlderBackfillFailed(cancelled) => {
            chat::reader::fail_backfill(s, &cancelled);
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
        Event::ReaderNavigation { .. } | Event::Proven(..) => Step::Skip,
        Event::HistoryInvalidated => {
            connection::handle_history_invalidated(s);
            Step::Applied
        }
        Event::SessionDeleted => {
            *session_deleted = true;
            connection::handle_session_deleted(s);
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
        Event::InboxDelta(delta) => content::handle_inbox_delta(s, delta, ctx.visible),
        Event::InboxFailed => {
            s.transcript_display.queue.failed();
            Step::Applied
        }
        Event::PromptAcknowledged { attempted, outcome } => {
            content::handle_prompt_acknowledged(s, attempted, outcome);
            Step::Applied
        }
        Event::ShellObserved { id } => {
            (s.composer.chat_hooks().observe_shell)(s, &id);
            Step::Applied
        }
        Event::Text(id, event) => {
            if let Some(reader) = &mut s.reader {
                reader.note_live(&id);
            }
            content::handle_text(s, id, event, ctx.visible, ctx.clock)
        }
        Event::Reasoning(id, event) => {
            if let Some(reader) = &mut s.reader {
                reader.note_live(&id);
            }
            content::handle_reasoning(s, id, event, ctx.visible, ctx.clock)
        }
        Event::StepUsage(id, usage) => {
            if let Some(reader) = &mut s.reader {
                reader.note_live(&id);
            }
            content::handle_step_usage(s, id, usage)
        }
        Event::Tool(id, tool) => {
            if let Some(reader) = &mut s.reader {
                reader.note_live(&id);
            }
            content::handle_tool(s, id, tool, ctx.visible)
        }
        Event::Done => {
            s.phase = Phase::Ready;
            s.transcript_display.reset_stream_throttle();
            if ctx.visible {
                chat::session_cache::remember(s);
            }
            Step::Applied
        }
        Event::Failed(unreadable) if ctx.content_lane => {
            connection::handle_content_failed(s, unreadable);
            Step::Applied
        }
        event @ (Event::AuthenticationRequired(..) | Event::Failed(_)) => {
            connection::handle_auth_or_failed(s, event)
        }
    }
}
