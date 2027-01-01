//! Session creation, switch/rebind/close guards, close, retire, and launcher return.
use super::super::{
    Launcher, Reply, State, TextEdit, Tx,
    selection::{clear_pending_warm_preview, placement_fence},
};
use crate::Phase;

#[cfg(test)]
pub(super) use crate::workspace::can_rebind_from;

#[derive(Clone, Copy)]
pub(super) struct CloseSessionInput {
    pub(super) is_launcher: bool,
    pub(super) can_change_session: bool,
    pub(super) device_busy: bool,
    pub(super) has_tab_edits: bool,
    pub(super) file_doc_pending_or_dirty: bool,
    pub(super) has_project_idle: bool,
    pub(super) has_workspace: bool,
    pub(super) has_active_session: bool,
    pub(super) phase_streaming: bool,
    pub(super) draft_empty: bool,
    pub(super) attachments_empty: bool,
    pub(super) has_unconfirmed_prompt: bool,
    pub(super) has_command_receipts: bool,
}

/// Pure guard deciding whether the active session can be closed back to the launcher.
pub(super) fn can_close_session_from(input: CloseSessionInput) -> bool {
    !input.is_launcher
        && input.can_change_session
        && !input.device_busy
        && !input.has_tab_edits
        && !input.file_doc_pending_or_dirty
        && input.has_project_idle
        && if input.has_workspace {
            input.has_active_session
        } else {
            !input.phase_streaming
                && input.draft_empty
                && input.attachments_empty
                && !input.has_unconfirmed_prompt
                && !input.has_command_receipts
        }
}

type PreSessionSelection = (
    Option<String>,
    Option<serde_json::Value>,
    bool,
    Option<codenomad_client::Sender<bool>>,
);

fn take_pre_session_creation_selection(s: &mut State) -> Option<PreSessionSelection> {
    let selection = s.composer.pre_session.creation_selection(s);
    s.composer.agent_picker = None;
    s.composer.thinking_picker = None;
    s.composer.pre_session.close_picker();
    let selection = selection?;
    let receipt = if selection.model_explicit {
        selection
            .model
            .as_ref()
            .and_then(crate::model_picker::ref_pair)
            .and_then(|(provider_id, model_id)| {
                let (_, saved) = s.workspace.as_ref()?.active_workspace()?;
                let (backend_id, server_id, folder) = (
                    saved.backend_id.clone(),
                    saved.server_id.clone(),
                    saved.folder.clone(),
                );
                let backend = s.screen.launcher().and_then(|l| {
                    let project = l.project.as_ref()?;
                    let mut backend = l.project_backend()?;
                    backend.session_directory = Some(project.path.clone());
                    Some(backend)
                });
                let settings_owner = backend
                    .as_ref()
                    .or_else(|| s.screen.launcher().and_then(|l| l.connection.as_ref()))
                    .map(crate::settings::ServerOwner::from_backend);
                let (tx, rx) = codenomad_client::bounded(1);
                s.prompt_history.record_pre_session_model_pick(
                    backend_id,
                    server_id,
                    folder,
                    backend,
                    settings_owner,
                    s.input_scope.clone(),
                    provider_id,
                    model_id,
                    selection.effective_agent.clone(),
                    rx,
                );
                Some(tx)
            })
    } else {
        None
    };
    Some((
        selection.agent,
        selection.model,
        selection.explicit,
        receipt,
    ))
}

pub fn create_blank(s: &mut State) {
    if !can_change_session(s) || crate::git::placement_unconfirmed(s) {
        return;
    }
    let dismiss = s.shell.floating_sessions();
    let target = crate::git::session_directory(s);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.creation_uncertain {
        return;
    }
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    let pre_selection = take_pre_session_creation_selection(s);
    s.notifications.supersede_navigation();
    let ticket = s.notifications.navigation_ticket();
    crate::timeline::search::cancel_destination(s);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    // A create request is never automatically retried. Refresh reconciles a lost response.
    l.job("rune.create_error", async move {
        let (pre_selection, pick_receipt) = match pre_selection {
            Some((agent, model, explicit, receipt)) => (Some((agent, model, explicit)), receipt),
            None => (None, None),
        };
        let directory = match target {
            crate::git::SessionDirectory::Root => p.path.clone(),
            crate::git::SessionDirectory::ResolveSession(session_id) => {
                match b.session_directory(&p, &session_id).await {
                    Ok(directory) => directory,
                    Err(_) => {
                        if let Some(receipt) = pick_receipt {
                            let _ = receipt.try_send(false);
                        }
                        return Ok(Reply::CreatePrecheckFailed);
                    }
                }
            }
        };
        let linked = !codenomad_client::same_server_path(&p.path, &directory);
        let created = if let Some((agent, model, explicit)) = pre_selection {
            b.create_untitled_session_with_selection(
                &p,
                &directory,
                agent.as_deref(),
                model.as_ref(),
                explicit,
            )
            .await
        } else {
            let default_model = b.default_model(&p, Some(&directory)).await;
            b.create_untitled_session_with_model(&p, &directory, default_model.as_ref())
                .await
        };
        let session = match created {
            Ok(session) => {
                if let Some(receipt) = pick_receipt {
                    let _ = receipt.try_send(true);
                }
                session
            }
            Err(error) if error.is::<codenomad_client::catalog::CreateRejected>() => {
                if let Some(receipt) = pick_receipt {
                    let _ = receipt.try_send(false);
                }
                return Ok(Reply::CreateRejected);
            }
            Err(_) if linked => {
                if let Some(receipt) = pick_receipt {
                    let _ = receipt.try_send(false);
                }
                return Ok(Reply::CreateUncertainLinked(directory));
            }
            Err(error) => {
                if let Some(receipt) = pick_receipt {
                    let _ = receipt.try_send(false);
                }
                return Err(error);
            }
        };
        let fence = placement_fence(&b, &p, &session.id);
        match b
            .bind_created_history_selection(&p, &session.id, &directory)
            .await
        {
            Ok((backend, _, slug, stamp)) => Ok(Reply::Created(
                backend,
                session.title,
                slug,
                String::new(),
                dismiss,
                Some(ticket),
                fence.map(|fence| (fence, stamp)),
            )),
            Err(_) => Ok(Reply::CreatedUnbound(session, String::new())),
        }
    });
}

pub fn create(s: &mut State, _: &mut Tx) {
    if !can_change_session(s) {
        return;
    }
    let dismiss = s.shell.floating_sessions();
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.creation_uncertain || l.title.text.trim().is_empty() {
        return;
    }
    let (Some(b), Some(p)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    let title = l.title.text.clone();
    let pre_selection = take_pre_session_creation_selection(s);
    s.notifications.supersede_navigation();
    let ticket = s.notifications.navigation_ticket();
    crate::timeline::search::cancel_destination(s);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    // A create request is never automatically retried. Refresh reconciles a lost response.
    l.job("rune.create_error", async move {
        let (pre_selection, pick_receipt) = match pre_selection {
            Some((agent, model, explicit, receipt)) => (Some((agent, model, explicit)), receipt),
            None => (None, None),
        };
        let created = if let Some((agent, model, explicit)) = pre_selection {
            b.create_session_with_selection(&p, &title, agent.as_deref(), model.as_ref(), explicit)
                .await
        } else {
            let default_model = b.default_model(&p, None).await;
            b.create_session_with_model(&p, &title, default_model.as_ref())
                .await
        };
        let session = match created {
            Ok(session) => {
                if let Some(receipt) = pick_receipt {
                    let _ = receipt.try_send(true);
                }
                session
            }
            Err(error) if error.is::<codenomad_client::catalog::CreateRejected>() => {
                if let Some(receipt) = pick_receipt {
                    let _ = receipt.try_send(false);
                }
                return Ok(Reply::CreateRejected);
            }
            Err(error) => {
                if let Some(receipt) = pick_receipt {
                    let _ = receipt.try_send(false);
                }
                return Err(error);
            }
        };
        let fence = placement_fence(&b, &p, &session.id);
        match b.bind_history_selection(&p, &session.id, true).await {
            Ok((backend, _, slug, stamp)) => Ok(Reply::Created(
                backend,
                session.title,
                slug,
                title,
                dismiss,
                Some(ticket),
                fence.map(|fence| (fence, stamp)),
            )),
            Err(_) => Ok(Reply::CreatedUnbound(session, title)),
        }
    });
}

pub(super) fn active_rebinding_failed(s: &State, id: &str) -> bool {
    !s.screen.is_launcher()
        && crate::workspace::active_session(s) == Some(id)
        && s.screen
            .launcher()
            .is_some_and(Launcher::is_rebinding_failed)
}

fn session_switch_allowed(s: &State) -> bool {
    crate::workspace::can_change_session(s)
}

pub fn can_change_session(s: &State) -> bool {
    session_switch_allowed(s)
}

pub fn can_open_child_session(s: &State) -> bool {
    s.screen.launcher().is_some() && session_switch_allowed(s)
}

pub(in crate::launcher) fn can_rebind(s: &State, id: &str) -> bool {
    crate::workspace::can_rebind_session(s, id)
}

pub(crate) fn clear_conversation_only(s: &mut State, forget_display: bool) {
    let voice_mode = s.composer.voice.mode;
    s.composer.voice.cancel_dictation();
    s.composer.live_voice.dismiss();
    s.attachments.cancel();
    s.composer.picker.reset();
    s.composer.device.cancel();
    s.commands = None;
    s.incoming = None;
    s.reader = None;
    s.agent = None;
    s.attachments = Default::default();
    s.composer = Default::default();
    s.composer.voice.mode = voice_mode;
    s.transcript_display.clear_session(forget_display);
    s.status_permissions.attach(None);
    s.status_services.attach(None);
    s.status_usage.invalidate();
    s.history_detached = false;
    s.stream_offline = false;
    s.loading_from_connected_workspace = false;
    s.messages.clear();
    s.chat_title.clear();
    s.draft = TextEdit::new("");
    s.phase = Phase::Ready;
}

pub(crate) fn can_close_session(s: &State) -> bool {
    let tab_key = s.workspace.as_ref().map(|ui| ui.active_key()).or_else(|| {
        s.screen
            .launcher()
            .and_then(|l| l.project.as_ref())
            .map(|p| p.id.as_str())
    });
    can_close_session_from(CloseSessionInput {
        is_launcher: s.screen.is_launcher(),
        can_change_session: can_change_session(s),
        device_busy: s.composer.device.busy(),
        has_tab_edits: tab_key.is_some_and(|key| s.documents.has_tab_edits(key)),
        file_doc_pending_or_dirty: s
            .files
            .as_ref()
            .is_some_and(|ui| ui.document.pending() || ui.document.dirty()),
        has_project_idle: s
            .screen
            .launcher()
            .is_some_and(|l| l.project.is_some() && !l.pending),
        has_workspace: s.workspace.is_some(),
        has_active_session: crate::workspace::active_session(s).is_some(),
        phase_streaming: s.phase == Phase::Streaming,
        draft_empty: s.draft.text.is_empty(),
        attachments_empty: s.composer.draft.attachments.is_empty(),
        has_unconfirmed_prompt: s.composer.unconfirmed_id().is_some(),
        has_command_receipts: s.command_receipts.has_for_state(s),
    })
}

pub fn close_session(s: &mut State, tx: &mut Tx) -> bool {
    if !can_close_session(s) {
        return false;
    }
    if let Some(id) = crate::workspace::active_session(s).map(str::to_owned) {
        crate::workspace::unselect_session(s, &id);
    }
    if let Some(agent) = s.agent.as_ref()
        && let Some((out_base, out_ws, out_ses)) = s.transcript_display.scope()
    {
        s.saved_form_drafts.save(out_base, out_ws, out_ses, agent);
    }
    s.notifications.supersede_navigation();
    crate::timeline::search::close(s);
    clear_conversation_only(s, false);
    s.show_launcher();
    if let Some(files) = &mut s.files {
        files.close_reader();
        files.online(false);
    }
    if s.git.owner.is_some() {
        crate::git::online(s, false);
    }
    if crate::files::detach_session(s) {
        crate::workspace::restore_files_mode(s);
    }
    crate::workspace::schedule_catalogue_refresh(s);
    tx.instant();
    true
}

pub(in crate::launcher) fn retire_session(s: &mut State, id: &str, recover_draft: bool) {
    let unselected = if recover_draft {
        crate::workspace::unselect_missing(s, id)
    } else {
        crate::workspace::unselect_session(s, id)
    };
    if !unselected {
        return;
    }
    if let Some(project_id) = s
        .screen
        .launcher()
        .and_then(|l| l.project.as_ref())
        .map(|p| p.id.clone())
    {
        s.session_snapshots.remove_session(&project_id, id);
        s.saved_form_drafts.remove_session(&project_id, id);
    }
    clear_pending_warm_preview(s, Some(id));
    clear_conversation_only(s, true);
    s.files = None;
    s.show_launcher();
    if let Some(l) = s.screen.launcher_mut() {
        l.sessions.retain(|row| row.id != id);
        l.bump_sessions_revision();
        l.error = recover_draft.then_some("rune.open_error");
        l.moved_session = (!recover_draft).then(|| id.to_owned());
        if recover_draft {
            l.move_destination = None;
        }
    }
}

#[cfg(feature = "test-support")]
pub fn back(s: &mut State) {
    if !matches!(s.phase, Phase::Ready | Phase::Failed)
        || (!s.draft.text.is_empty() && s.workspace.is_none())
        || crate::agent::navigation_blocked(s)
        || s.screen.launcher().is_none()
    {
        return;
    }
    crate::workspace::capture(s);
    s.agent = None;
    s.commands = None;
    s.incoming = None;
    s.reader = None;
    s.files = None;
    if let Some(git) = &mut s.git.owner {
        git.online(false);
        git.close_preview();
    }
    s.show_launcher();
    super::listing::list(s, false);
}
