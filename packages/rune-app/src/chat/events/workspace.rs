use super::Step;
use super::connection::suspend_preserving_page_retry;
use crate::{Phase, State, chat, git, settings};
use codenomad_client::transport::WorkspaceEvent;

pub(super) fn handle_workspace(
    s: &mut State,
    event: WorkspaceEvent,
    workspace_attention: Option<bool>,
) -> Step {
    let has_workspace_attention =
        workspace_attention.unwrap_or_else(|| uses_workspace_attention(s));
    match event {
        WorkspaceEvent::CommandsChanged => {
            s.composer.picker.commands_changed(&s.reads, &s.wake);
        }
        WorkspaceEvent::MentionsChanged => {
            s.composer.picker.mentions_changed(&s.reads, &s.wake);
        }
        WorkspaceEvent::AgentsChanged => s.composer.agents_refresh.changed(),
        WorkspaceEvent::ProvidersChanged { .. } => s.composer.agents_refresh.models_changed(),
        WorkspaceEvent::PermissionModeChanged { root } => {
            s.status_permissions.invalidate(root.as_deref());
        }
        WorkspaceEvent::PluginsChanged { directory, .. } => {
            s.status_services.invalidate_plugins(directory.as_deref());
        }
        event @ (WorkspaceEvent::IntegrationsChanged { .. }
        | WorkspaceEvent::IntegrationCatalogChanged { .. }
        | WorkspaceEvent::ShellExited { .. }
        | WorkspaceEvent::SessionJobsChanged { .. }) => {
            s.status_services.event(&event);
        }
        event @ WorkspaceEvent::SessionGoalChanged { .. } => {
            s.status_services.event(&event);
            chat::mission_event(s, Some(&event));
        }
        WorkspaceEvent::McpStatusChanged { .. } => {
            s.status_services.invalidate_mcp();
        }
        WorkspaceEvent::ServicesConfigChanged { .. } => {
            s.status_services.invalidate_services_config();
        }
        WorkspaceEvent::ComposerCataloguesChanged => {
            s.composer.picker.commands_changed(&s.reads, &s.wake);
            s.composer.picker.mentions_changed(&s.reads, &s.wake);
            s.composer.agents_refresh.models_changed();
        }
        WorkspaceEvent::SessionRequest { form, id } => {
            let local_attention = !has_workspace_attention;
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
        WorkspaceEvent::SessionRequestResolved { form, id } => {
            let local_attention = !has_workspace_attention;
            if let Some(agent) = &mut s.agent {
                if local_attention {
                    agent.resolve_request(form, &id);
                } else {
                    agent.refresh_settled_request(form, &id);
                }
            }
        }
        WorkspaceEvent::SessionExecution { notice } => {
            if !has_workspace_attention && let Some(agent) = &mut s.agent {
                let verify = notice.is_some();
                agent.attention.execution(notice);
                if verify {
                    agent.refresh_session(false);
                }
            }
        }
        WorkspaceEvent::SessionCompacted { id } => {
            if !has_workspace_attention && let Some(agent) = &mut s.agent {
                agent.attention.compacted(id);
                agent.refresh_session(false);
            }
        }
        event @ WorkspaceEvent::OpenCodeNotice { .. } => {
            if !has_workspace_attention {
                (s.notifications.relay_notice_fn())(s, event);
            }
        }
        WorkspaceEvent::PermissionReceiptsChanged { message } => {
            s.transcript_display.receipts.invalidate(message);
            return Step::Skip;
        }
        WorkspaceEvent::ProviderUsageRefresh(directory) => {
            s.status_usage.refresh(directory.as_deref());
        }
        WorkspaceEvent::TemporaryChanged { folders } => {
            s.temporary.queue_temporary_folders(folders);
        }
        WorkspaceEvent::SidecarUpdated(sidecar) => {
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
                WorkspaceEvent::SidecarUpdated(sidecar),
            );
        }
        WorkspaceEvent::SidecarRemoved { id } => {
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
                WorkspaceEvent::SidecarRemoved { id },
            );
        }
        WorkspaceEvent::PanelScriptsChanged => {
            s.panel_scripts.revalidate();
            return Step::Skip;
        }
        WorkspaceEvent::PanelNotesChanged { id } => {
            s.panel_scripts.notes_changed(&id);
            return Step::Skip;
        }
        WorkspaceEvent::PanelPluginDataChanged {
            id,
            plugin_id,
            scope,
            session_id,
        } => {
            s.panel_scripts.plugin_data_changed(
                id.as_deref(),
                &plugin_id,
                &scope,
                session_id.as_deref(),
            );
            return Step::Skip;
        }
        event => {
            if let WorkspaceEvent::Stopped {
                workspace_id,
                deleted,
                temporary_retained,
            } = &event
            {
                s.session_snapshots.remove_workspace(workspace_id);
                crate::launcher::clear_pending_warm_preview(s, None);
                s.saved_form_drafts.remove_workspace(workspace_id);
                s.temporary
                    .queue_stopped(workspace_id.clone(), *deleted, *temporary_retained);
            }
            if let WorkspaceEvent::SessionMoved {
                workspace_id,
                session_id,
            } = &event
            {
                s.session_snapshots.remove_session(workspace_id, session_id);
                crate::launcher::clear_pending_warm_preview(s, Some(session_id));
                s.loading_from_connected_workspace = false;
                s.composer.clear_optimistic(None);
                s.status_permissions.online(false);
                s.status_services.location_moved();
                s.status_usage.disconnect();
                chat::reader::suspend_unbound(s);
                if let Some(reader) = &mut s.reader {
                    reader.revoke_prefetch();
                }
                s.composer.picker.set_attachments_supported(false);
                s.attachments.cancel();
                s.transcript_display.queue.clear();
                s.messages.clear();
                s.transcript_display.note_session_candidates_changed();
                s.history_detached = false;
                s.can_older = false;
                s.phase = Phase::Reconnecting;
                if let Some(agent) = &mut s.agent {
                    agent.attention.disconnected();
                }
                if chat::active_session(s) == Some(session_id.as_str())
                    && let Some(l) = s.screen.launcher_mut()
                {
                    l.rebind_after_send = Some(session_id.clone());
                }
            } else if let WorkspaceEvent::Stopped { deleted, .. } = &event {
                s.stream_offline = true;
                s.status_permissions.detach();
                s.status_usage.disconnect();
                suspend_preserving_page_retry(s);
                if let Some(reader) = &mut s.reader
                    && reader.provisional()
                    // A deleted workspace takes its preview with it.
                    && let Some(prior) = deleted
                        .then(|| reader.drop_preview())
                        .or_else(|| reader.expire_preview())
                {
                    (s.messages, s.can_older) = prior;
                    s.transcript_display.note_session_candidates_changed();
                }
                s.composer.picker.set_attachments_supported(false);
                s.attachments.cancel();
                s.phase = Phase::Failed;
                if let Some(agent) = &mut s.agent {
                    agent.mark_offline();
                    agent.attention.disconnected();
                }
            }
            if let WorkspaceEvent::Stopped { workspace_id, .. } = &event
                && let Some(agent) = &mut s.agent
            {
                agent.workspace_stopped(workspace_id);
            }
            chat::mission_event(s, Some(&event));
            git::event(s, &event);
            if let Some(files) = &mut s.files {
                files.event(event);
            }
        }
    }
    Step::Applied
}

fn uses_workspace_attention(s: &State) -> bool {
    let Some(launcher) = s.screen.launcher() else {
        return false;
    };
    if launcher.authentication_required || launcher.catalogue_watch.is_none() {
        return false;
    }
    let active_binding = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.active_binding())
        .or_else(|| s.transcript_display.messages.backend());
    match active_binding {
        Some(binding) => match s.workspace.as_ref() {
            Some(ui) => ui.watches_backend(s, binding),
            None => launcher
                .connection
                .as_ref()
                .is_some_and(|conn| conn.same_authority(binding)),
        },
        None => true,
    }
}
