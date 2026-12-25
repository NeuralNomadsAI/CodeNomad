use super::Step;
#[cfg(target_arch = "wasm32")]
use crate::platform;
use crate::{
    Phase, State, agent,
    backend::Backend,
    chat, git, settings,
    transport::{self, Event},
};

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn relay_stream_pin_mismatch_opens_launcher_for_repair() {
    use crate::files::test_http::{Http, wait};
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};
    use serde_json::json;
    use std::sync::Arc;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let profile: RemoteServerProfile = serde_json::from_value(json!({
            "id": "pinned", "name": "LAN", "baseUrl": "https://lan.example", "tlsPin": "ab".repeat(32),
        })).unwrap();
        let meta = json!({"apiContract":1,"serverId":"remote"});
        let host = http.backend.clone();
        let saved = profile.clone();
        let admit = tokio::spawn(async move { admit_profile(&host, &saved).await });
        let req = http.accept().await;
        assert!(req.header.starts_with("GET /api/backends/pinned/api/meta "));
        let body = meta.to_string();
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-CodeNomad-Backend-Authority: {}\r\nConnection: close\r\n\r\n",
            body.len(),
            "a".repeat(43)
        );
        req.send(&headers, body.as_bytes()).await;
        let backend = wait(admit).await.unwrap().unwrap();
        let (out, events) = codenomad_client::bounded(16);
        let (_commands, input) = codenomad_client::bounded(4);
        let run = tokio::spawn(transport::run_backend(
            backend.clone(),
            out,
            input,
            Arc::new(|| {}),
        ));
        let attest = http.accept().await;
        assert!(
            attest
                .header
                .starts_with("GET /api/backends/pinned/api/meta ")
        );
        attest.reply(200, meta).await;
        let sse = http.accept().await;
        assert!(
            sse.header
                .starts_with("GET /api/backends/pinned/api/events?")
        );
        sse.reply(502, json!({"error":"tls_pin_mismatch"})).await;

        assert!(matches!(
            wait(events.recv()).await.unwrap(),
            Event::Connected(_)
        ));
        let event = wait(events.recv()).await.unwrap();
        assert!(matches!(&event, Event::AuthenticationRequired(_)));
        let mut s = crate::init();
        let mut launcher = crate::launcher::Launcher::new(s.wake.clone());
        launcher.connection = Some(backend.clone());
        launcher.saved_server = Some(crate::launcher::saved_server::Selection::fixture_connected(
            profile,
            backend,
            "remote".into(),
        ));
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(launcher)),
        };
        assert!(matches!(
            handle_auth_or_failed(&mut s, event),
            Step::Applied
        ));
        assert!(s.screen.is_launcher());
        let launcher = s.screen.launcher().unwrap();
        assert_eq!(launcher.error, Some("remoteBrowse.tlsPinMismatch"));
        assert!(launcher.password_required);
        wait(run).await.unwrap().unwrap();
        http.quiet().await;
    });
}

pub(super) fn handle_connected(s: &mut State, backend: Backend, affects_preferences: bool) {
    s.renew_scope_if_moved();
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
    (s.composer.chat_hooks().prune_stale_recall)(s);
    git::connected(s, &backend);
    if affects_preferences {
        settings::connected(s, &backend);
    }
    let restore_files_mode = s.workspace_hooks.chat().restore_files_mode;
    restore_files_mode(s);
    if s.agent.is_none() {
        let mut ui = agent::Ui::new(agent::start(backend.clone(), s.wake.clone()));
        if let Some((drafts, reasons)) =
            s.saved_form_drafts
                .take(&backend.base, &backend.workspace, &backend.session)
        {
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

pub(super) fn handle_agent_hint(s: &mut State, catalog: bool) {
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
        chat::mission_event(s, None);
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

pub(super) fn handle_observed_running(s: &mut State, running: bool, version: u64) {
    if running {
        s.composer.running_revision = s.composer.running_revision.wrapping_add(1);
    }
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
    if !running && !s.phase.running() && !s.agent.as_ref().is_some_and(|a| a.running) {
        s.composer.escape_abort_at = None;
    }
}

pub(super) fn handle_preferences(s: &mut State, owner: codenomad_client::settings::Owner) {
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

pub(super) fn handle_reconnecting(s: &mut State, stream_lost: bool) {
    s.panel_scripts.forget_pending();
    s.loading_from_connected_workspace = false;
    let keep_stream_authority = matches!(
        s.phase,
        Phase::Ready | Phase::Streaming | Phase::StreamDisconnected { .. }
    );
    s.stream_offline = true;
    if stream_lost {
        s.conversation_stream_connected = false;
    }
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
        a.mark_offline();
        a.attention.disconnected();
    }
}

pub(super) fn handle_history_invalidated(s: &mut State) {
    reset_history(s, false);
}

pub(super) fn handle_session_deleted(s: &mut State) {
    reset_history(s, true);
}

fn reset_history(s: &mut State, unbind_pictures: bool) {
    chat::session_cache::invalidate_current(s);
    if let Some((_, ws, ses)) = s
        .transcript_display
        .scope()
        .map(|(b, w, s)| (b.to_owned(), w.to_owned(), s.to_owned()))
    {
        s.saved_form_drafts.remove_session(&ws, &ses);
        // A deleted conversation, unlike one cut short, has no place left to keep.
        if unbind_pictures {
            s.session_snapshots.remove_session(&ws, &ses);
        }
    }
    s.loading_from_connected_workspace = false;
    s.transcript_display.messages.invalidate_boundary();
    chat::reader::cancel_page(s);
    s.history_error = false;
    s.transcript_display.receipts.clear();
    s.transcript_display.children.clear();
    s.transcript_display.tool_clock.reset();
    if unbind_pictures {
        s.transcript_display.pictures.unbind();
    } else {
        s.transcript_display.pictures.clear();
    }
    if let Some(reader) = &mut s.reader {
        reader.revoke_prefetch();
        reader.forget_window();
    }
    chat::reader::invalidate(s);
    s.composer.picker.set_attachments_supported(false);
    s.attachments.cancel();
    s.composer.clear_optimistic(None);
    s.transcript_display.queue.clear();
    s.messages.clear();
    s.transcript_display.note_session_candidates_changed();
    s.history_detached = false;
    s.can_older = false;
    s.paging = false;
    s.phase = Phase::Reconnecting;
}

pub(super) fn handle_workspace_missing(s: &mut State) {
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
    s.transcript_display.pictures.unbind();
    s.transcript_display.queue.clear();
    s.transcript_display.usage_family.close();
    #[cfg(target_arch = "wasm32")]
    {
        s.phase = Phase::WorkspaceMissing;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        s.phase = Phase::Failed;
        if let Some(l) = s.screen.launcher_mut() {
            l.lose_saved_server_project();
        }
    }
}

pub(super) fn handle_content_failed(s: &mut State, unreadable: bool) {
    let mut show_outline = false;
    // The reader asked for the end while an older page was up, and no end can be read: that page
    // goes, and the conversation continues from what arrives.
    if unreadable
        && s.history_detached
        && s.reader
            .as_ref()
            .is_some_and(chat::reader::Reader::resuming_latest)
    {
        // Position, bookmark and layout start again from the end, as `latest` does.
        chat::reader::release_position(s);
        s.messages.clear();
        s.history_detached = false;
        s.can_older = false;
        s.transcript_display.note_session_candidates_changed();
        s.transcript_display
            .reading_mut()
            .note_content_layout_change();
        if let Some(reader) = &mut s.reader {
            reader.anchor_in_place(chat::reading::Bookmark::Latest);
            reader.set_history_gap(false);
        }
        crate::timeline::structure_changed(s);
    }
    if let Some(reader) = &mut s.reader {
        reader.failed(unreadable);
        if reader.has_confirmed_fallback() {
            (s.messages, s.can_older) = reader.drop_preview();
            s.transcript_display.note_session_candidates_changed();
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
    if let Some(reader) = &mut s.reader
        && let Some(backend) = s.transcript_display.messages.backend()
    {
        reader.read_unfinished_reply(&s.messages, backend, &s.wake);
    }
    chat::reader::fail_pending_page(s);
    s.paging = false;
    s.history_error = true;
    if s.conversation_stream_connected
        && (matches!(s.phase, Phase::Loading | Phase::Ready | Phase::Streaming)
            || s.phase.reconnecting())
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

pub(super) fn handle_auth_or_failed(s: &mut State, event: Event) -> Step {
    let is_auth = matches!(&event, Event::AuthenticationRequired(..));
    if let Event::AuthenticationRequired(auth) = event {
        if !settings::conversation_authentication(s, auth) {
            return Step::Skip;
        }
        // The transport emits exact refusals for undispatched commands before auth expires.
        // Any attempt still pending has no receipt.
        if s.composer.deferred_prompt_receipt.is_none() {
            (s.composer.chat_hooks().settle_pending)(s, transport::PromptOutcome::Unconfirmed);
        }
    }
    if is_auth {
        crate::timeline::go_offline(s);
        s.conversation_stream_connected = false;
        s.session_snapshots.clear();
        crate::launcher::clear_pending_warm_preview(s, None);
        s.saved_form_drafts.clear();
    }
    s.stream_offline = true;
    s.loading_from_connected_workspace = false;
    s.transcript_display.tool_clock.pause();
    s.transcript_display.receipts.clear();
    s.transcript_display.children.clear();
    s.transcript_display.usage_family.close();
    #[cfg(target_arch = "wasm32")]
    if !platform::pairing::required(s) {
        platform::pairing::observe(s);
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
    // A session being renewed comes back by itself: nothing to retry.
    s.phase = if is_auth
        && s.screen
            .launcher()
            .is_some_and(crate::launcher::Launcher::renewing_managed_session)
    {
        Phase::Reconnecting
    } else {
        Phase::Failed
    };
    if let Some(a) = s.agent.as_mut() {
        a.mark_offline();
        a.attention.disconnected();
    }
    Step::Applied
}

pub(super) fn handle_incoming_closed(s: &mut State) -> bool {
    if !s
        .incoming
        .as_ref()
        .is_some_and(|receiver| receiver.is_closed() && receiver.is_empty())
    {
        return false;
    }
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
            (s.composer.chat_hooks().settle_pending)(s, transport::PromptOutcome::Unconfirmed);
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
            a.mark_offline();
            a.attention.disconnected();
        }
        if !terminal_phase {
            s.phase = Phase::Failed;
        }
        return true;
    }
    false
}

pub(super) fn suspend_preserving_page_retry(s: &mut State) {
    let saved_retry = s.transcript_display.timeline.page_retry;
    let saved_history_error = s.history_error;
    let pending_edge = s
        .transcript_display
        .timeline
        .paging
        .as_ref()
        .map(|(_, edge)| *edge);
    chat::reader::suspend_unbound(s);
    if let Some(edge) = pending_edge.or(saved_retry) {
        s.transcript_display.timeline.page_retry = Some(edge);
        s.history_error = true;
    } else {
        s.history_error = saved_history_error;
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn on_pairing_lost(s: &mut State) {
    crate::timeline::go_offline(s);
    chat::reader::cancel_page(s);
    s.transcript_display.reading_mut().discard_passage();
    s.transcript_display.pictures.unbind();
    s.composer.voice.cancel_dictation();
    s.composer.live_voice.dismiss();
    s.composer.device.cancel();
    s.session_snapshots.clear();
    crate::launcher::clear_pending_warm_preview(s, None);
    s.shell.direct.clear_pending_push_route();
    crate::settings::on_pairing_lost(s);
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn poll_pairing(s: &mut State, tx: &mut rune::Tx) -> bool {
    let was_pairing_required = platform::pairing::required(s);
    let changed = platform::pairing::poll(
        s,
        tx,
        |s, tx| {
            crate::chat::events::poll_chat(s, 64);
            s.composer.picker.set_attachments_supported(false);
            let _ = (s.composer.chat_hooks().poll_menu)(s, tx);
        },
        crate::chat::reader::cancel_page,
    );
    if !was_pairing_required && platform::pairing::required(s) {
        on_pairing_lost(s);
    }
    changed
}
