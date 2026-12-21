use super::{confirms_prompt, defer_prompt_receipt};
use crate::{State, chat, transport::Event};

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
                | codenomad_client::transport::WorkspaceEvent::ShellExited { .. }
                | codenomad_client::transport::WorkspaceEvent::SessionJobsChanged { .. }),
            ) => s.status_services.event(&event),
            Event::InboxDelta(delta) => match &delta {
                codenomad_client::inbox::InboxDelta::Upsert(item) => {
                    (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &item.id);
                }
                codenomad_client::inbox::InboxDelta::Delivery { id, .. }
                | codenomad_client::inbox::InboxDelta::Removed(id) => {
                    (s.composer.chat_hooks().confirm_unconfirmed_id)(s, id);
                }
            },
            Event::Inbox {
                items,
                authoritative: true,
                ..
            } => {
                for item in &items {
                    (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &item.id);
                }
            }
            Event::PromptAcknowledged { attempted, outcome } => {
                if shell_id.as_ref() == Some(&attempted)
                    || defer_prompt_receipt(s, &attempted, &outcome)
                {
                    receipt = Some((attempted, outcome));
                } else {
                    (s.composer.chat_hooks().acknowledge)(s, &attempted, outcome);
                }
            }
            Event::Message(m) => {
                if m.role == "user" {
                    (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &m.id);
                }
            }
            Event::History(messages) => {
                for m in &messages {
                    if m.role == "user" {
                        (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &m.id);
                    }
                }
            }
            Event::Sync(page) | Event::ReaderSync { page, .. } => {
                for m in &page.rows {
                    if m.role == "user" {
                        (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &m.id);
                    }
                }
            }
            Event::GuardedReaderSync { page, fence, .. } if fence.is_current() => {
                for m in &page.rows {
                    if m.role == "user" {
                        (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &m.id);
                    }
                }
            }
            _ => {}
        }
    }
    let _ = chat::reader::settle_discarded_inbox(s);
    if shell_seen && let Some(id) = shell_id {
        (s.composer.chat_hooks().observe_shell)(s, &id);
    }
    if let Some((attempted, outcome)) = receipt {
        (s.composer.chat_hooks().acknowledge)(s, &attempted, outcome);
    }
    session_deleted
}
