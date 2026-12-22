use super::{Cache, State, Tab, Tx, Ui, drafts, notification};

fn other_same_backend_healthy_stream(
    ui: &Ui,
    active_has_healthy_stream: bool,
    index: usize,
) -> bool {
    let Some(binding) = ui.entries[index].binding.as_ref() else {
        return false;
    };
    let active_healthy = active_has_healthy_stream
        && ui
            .active_binding()
            .is_some_and(|ab| ab.client.same_connection(&binding.client));
    active_healthy
        || ui.entries.iter().enumerate().any(|(other_index, other)| {
            other_index != index
                && other
                    .cache
                    .as_ref()
                    .is_some_and(Cache::has_healthy_conversation_stream)
                && other
                    .binding
                    .as_ref()
                    .is_some_and(|ob| ob.client.same_connection(&binding.client))
        })
}

fn entry_workspace_attention(s: &State, ui: &Ui, index: usize) -> bool {
    match ui.entries[index].binding.as_ref() {
        Some(binding) => super::background_watches::backend_has_watch_in(s, Some(ui), binding),
        None => s
            .screen
            .launcher()
            .is_some_and(|l| !l.authentication_required && l.catalogue_watch.is_some()),
    }
}

pub(super) fn poll_cached(
    s: &mut State,
    ui: &mut Ui,
    now: Option<f64>,
    tx: &mut Tx,
) -> (bool, Vec<(usize, String)>) {
    let active = ui
        .entries
        .iter()
        .any(|entry| entry.cache.is_some())
        .then(|| Cache::park(s));
    let active_has_healthy_stream = active
        .as_ref()
        .is_some_and(Cache::has_healthy_conversation_stream);
    let mut changed = false;
    let mut has_more = false;
    let mut drafts_changed = false;
    let mut projection_sync: Vec<(super::ProjectScope, String)> = Vec::new();
    let mut deleted_by_tab: Vec<(usize, String)> = Vec::new();
    let mut unconfirmed_updates = Vec::new();
    let mut command_updates = Vec::new();
    for index in 0..ui.entries.len() {
        let other_healthy_stream = ui.entries[index].cache.is_some()
            && (active_has_healthy_stream
                || ui.entries.iter().enumerate().any(|(other_index, other)| {
                    other_index != index
                        && other
                            .cache
                            .as_ref()
                            .is_some_and(Cache::has_healthy_conversation_stream)
                }));
        let other_same_backend_healthy = ui.entries[index].cache.is_some()
            && other_same_backend_healthy_stream(ui, active_has_healthy_stream, index);
        let workspace_attention =
            ui.entries[index].cache.is_some() && entry_workspace_attention(s, ui, index);
        let item = &mut ui.entries[index];
        if index != ui.active {
            let checked = item.visits.poll_checks();
            changed |= checked.changed;
            for id in checked.deleted {
                deleted_by_tab.push((index, id));
            }
        }
        if let Some(cache) = item.cache.take() {
            cache.apply(s);
            let awaiting_prompt = s.composer.pending();
            let prev_unconfirmed = s.composer.unconfirmed_id().map(str::to_owned);
            let prev_command = s
                .composer
                .settled_command()
                .map(|(id, accepted)| (id.to_owned(), accepted));
            let hidden = crate::chat::events::poll_hidden_chat_with_peer(
                s,
                8,
                other_healthy_stream,
                other_same_backend_healthy,
                workspace_attention,
            );
            let hidden_changed = hidden.changed;
            let session_deleted = hidden.deleted;
            has_more |= hidden.has_more;
            let input_changed = !session_deleted && crate::composer::poll_queued_input(s, tx);
            changed |= hidden_changed || input_changed;
            let mut capture_here = |item: &mut super::Entry, s: &State| {
                let before = match &item.saved {
                    super::Tab::Workspace(w) => w.active_session_id.as_ref().map(|id| {
                        (
                            super::ProjectScope::from_workspace(w),
                            id.clone(),
                            item.clear_authority.get(id).cloned(),
                        )
                    }),
                    super::Tab::Blank | super::Tab::SideCar(_) => None,
                };
                let captured = drafts::capture_draft(item, s);
                let auth_changed = before
                    .as_ref()
                    .is_some_and(|(_, id, prev)| item.clear_authority.get(id) != prev.as_ref());
                if captured || auth_changed {
                    drafts_changed = true;
                    if let Some((scope, id, _)) = before {
                        projection_sync.push((scope, id));
                    }
                }
            };
            if session_deleted
                && let Some(id) = match &item.saved {
                    super::Tab::Workspace(saved) => saved.active_session_id.clone(),
                    super::Tab::Blank | super::Tab::SideCar(_) => None,
                }
            {
                capture_here(item, s);
                item.pending_deleted.insert(id);
            }
            changed |= crate::files::poll_notices(s);
            crate::workspace::hooks::collect_notifications(s, &|s| {
                notification::entry_target(item, s)
            });
            let next_unconfirmed = s.composer.unconfirmed_id().map(str::to_owned);
            let unconfirmed_cleared = prev_unconfirmed.is_some() && next_unconfirmed.is_none();
            if prev_unconfirmed != next_unconfirmed
                && let Tab::Workspace(saved) = &item.saved
                && let Some(session_id) = saved.active_session_id.as_deref()
                && item
                    .binding
                    .as_ref()
                    .is_some_and(|b| b.session == session_id)
            {
                unconfirmed_updates.push((
                    saved.clone(),
                    session_id.to_owned(),
                    prev_unconfirmed,
                    next_unconfirmed,
                ));
            }
            let command_changed = prev_command
                .as_ref()
                .map(|(id, accepted)| (id.as_str(), *accepted))
                != s.composer.settled_command();
            if command_changed && let Some((id, accepted)) = s.composer.settled_command() {
                command_updates.push((id.to_owned(), accepted));
            }
            if input_changed
                || awaiting_prompt && !s.composer.pending()
                || unconfirmed_cleared
                || command_changed
            {
                capture_here(item, s);
            }
            if let Some(now) = now {
                changed |= s.files.as_mut().is_some_and(|files| files.poll(now));
                changed |= crate::git::poll(s, now, tx);
            }
            #[cfg(target_arch = "wasm32")]
            if now.is_none() {
                changed |= crate::git::poll_notices(s, tx);
            }
            item.cache = Some(Cache::park(s));
        }
    }
    if let Some(active) = active {
        active.apply(s);
    }
    for (id, accepted) in command_updates {
        if accepted {
            crate::composer::confirm_shell(s, &id);
        }
        drafts::finish_saved_command_for(s.temporary.stashed_for_snapshot_mut(), ui, &id, accepted);
    }
    for (scope, id) in projection_sync {
        drafts::sync_pending_closed_projections(ui, &scope, &id);
    }
    for (saved, session_id, prev, next) in unconfirmed_updates {
        if let Some(attempt_id) = next {
            drafts::note_unconfirmed_for(s, ui, &saved, &session_id, &attempt_id);
        } else if let Some(attempt_id) = prev {
            drafts::confirm_unconfirmed_for(s, ui, &saved, &session_id, &attempt_id);
        }
    }
    if drafts_changed {
        ui.changed();
    }
    if has_more {
        tx.wake_after(std::time::Duration::ZERO);
    }
    (changed, deleted_by_tab)
}

/// Drains queued conversation events (including prompt confirmations and `Event::SessionDeleted`)
/// on an inactive tab before tab closure recovers or archives drafts.
pub(super) fn drain_inactive_for_close(s: &mut State, index: usize) -> bool {
    let Some(mut ui) = s.workspace.take() else {
        return false;
    };
    if index == ui.active || index >= ui.entries.len() || ui.entries[index].cache.is_none() {
        s.workspace = Some(ui);
        return false;
    }
    crate::settings::suspend_workspace_picture_unbinds(s);
    let active = Cache::park(s);
    let active_has_healthy_stream = active.has_healthy_conversation_stream();
    let other_healthy_stream = active_has_healthy_stream
        || ui.entries.iter().enumerate().any(|(other_index, other)| {
            other_index != index
                && other
                    .cache
                    .as_ref()
                    .is_some_and(Cache::has_healthy_conversation_stream)
        });
    let other_same_backend_healthy =
        other_same_backend_healthy_stream(&ui, active_has_healthy_stream, index);
    let workspace_attention = entry_workspace_attention(s, &ui, index);
    let mut session_deleted = false;
    let mut drafts_changed = false;
    let mut projection_sync: Vec<(super::ProjectScope, String)> = Vec::new();
    let mut unconfirmed_update = None;
    {
        let item = &mut ui.entries[index];
        if let Some(cache) = item.cache.take() {
            cache.apply(s);
            let prev_unconfirmed = s.composer.unconfirmed_id().map(str::to_owned);
            session_deleted = crate::chat::events::poll_hidden_chat_with_peer(
                s,
                1024,
                other_healthy_stream,
                other_same_backend_healthy,
                workspace_attention,
            )
            .deleted;
            let next_unconfirmed = s.composer.unconfirmed_id().map(str::to_owned);
            if prev_unconfirmed != next_unconfirmed
                && let Tab::Workspace(saved) = &item.saved
                && let Some(session_id) = saved.active_session_id.as_deref()
                && item
                    .binding
                    .as_ref()
                    .is_some_and(|b| b.session == session_id)
            {
                unconfirmed_update = Some((
                    saved.clone(),
                    session_id.to_owned(),
                    prev_unconfirmed,
                    next_unconfirmed,
                ));
            }
            let before = match &item.saved {
                super::Tab::Workspace(w) => w.active_session_id.as_ref().map(|id| {
                    (
                        super::ProjectScope::from_workspace(w),
                        id.clone(),
                        item.clear_authority.get(id).cloned(),
                    )
                }),
                super::Tab::Blank | super::Tab::SideCar(_) => None,
            };
            let captured = drafts::capture_draft(item, s);
            let auth_changed = before
                .as_ref()
                .is_some_and(|(_, id, prev)| item.clear_authority.get(id) != prev.as_ref());
            if captured || auth_changed {
                drafts_changed = true;
                if let Some((scope, id, _)) = before {
                    projection_sync.push((scope, id));
                }
            }
            item.cache = Some(Cache::park(s));
        }
    }
    active.apply(s);
    for (scope, id) in projection_sync {
        drafts::sync_pending_closed_projections(&mut ui, &scope, &id);
    }
    if let Some((saved, session_id, prev, next)) = unconfirmed_update {
        if let Some(attempt_id) = next {
            drafts::note_unconfirmed_for(s, &mut ui, &saved, &session_id, &attempt_id);
        } else if let Some(attempt_id) = prev {
            drafts::confirm_unconfirmed_for(s, &mut ui, &saved, &session_id, &attempt_id);
        }
    }
    if drafts_changed {
        ui.changed();
    }
    s.workspace = Some(ui);
    crate::settings::resume_workspace_picture_unbinds(s);
    session_deleted
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn poll_cached_notifications(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut ui) = s.workspace.take() else {
        return false;
    };
    crate::platform::pairing::set_defer_checks(s, true);
    crate::settings::suspend_workspace_picture_unbinds(s);
    ui.background_watches.sync(&ui.entries, s);
    let (mut changed, deleted_by_tab) = poll_cached(s, &mut ui, None, tx);
    s.workspace = Some(ui);
    changed |= crate::settings::resume_workspace_picture_unbinds(s);
    crate::platform::pairing::flush_deferred_checks(s);
    for (index, id) in deleted_by_tab {
        changed |= drafts::recover_missing_session_draft_in(s, Some(index), &id);
    }
    changed
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{
        files::test_http::{Http, wait},
        panel_scripts,
        workspace::state::entry,
    };
    use codenomad_client::{
        bounded,
        panel_scripts::Package,
        transport::{Event, WorkspaceEvent},
    };

    fn fixture_package() -> Package {
        Package {
            id: "test.design".into(),
            name: "Design".into(),
            version: "1.0.0".into(),
            digest: "reviewed".into(),
            ..Package::default()
        }
    }

    async fn settle_initial_listing(s: &mut State, http: &Http) {
        let mut tx = Tx::default();
        panel_scripts::poll(s, 1.0, &mut tx);
        let initial = http.accept().await;
        assert!(initial.header.starts_with("GET /api/panel-scripts "));
        initial.reply(200, serde_json::json!([])).await;
        wait(async {
            while s.panel_scripts.busy() {
                panel_scripts::poll(s, 1.0, &mut Tx::default());
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
    }

    #[test]
    fn poll_cached_and_drain_inactive_preserve_active_panel_scripts_without_extra_listing() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            s.screen = crate::Screen::Chat {
                launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
            };
            s.conversation_stream_connected = true;
            s.panel_scripts.attach(Some(&http.backend));
            let (active_events, active_incoming) = bounded(4);
            s.incoming = Some(active_incoming);
            if !s.shell.visible(1) {
                crate::shell::toggle_panel(&mut s, 1, &mut Tx::default());
            }

            // Prepare an inactive tab whose panel_scripts catalogue is already listed before it is
            // cached so we can observe real per-tab invalidation without touching the active tab.
            let mut inactive = crate::init();
            inactive.screen = crate::Screen::Chat {
                launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
            };
            inactive.conversation_stream_connected = true;
            inactive.panel_scripts.attach(Some(&http.backend));
            if !inactive.shell.visible(1) {
                crate::shell::toggle_panel(&mut inactive, 1, &mut Tx::default());
            }
            settle_initial_listing(&mut inactive, &http).await;
            assert!(inactive.panel_scripts.is_listed());
            let (inactive_events, inactive_incoming) = bounded(4);
            inactive.incoming = Some(inactive_incoming);

            let mut ui = Ui::new();
            ui.ready = true;
            let mut second = entry("tab-1".into(), Tab::Blank);
            second.cache = Some(Cache::take(&mut inactive));
            ui.entries.push(second);
            s.workspace = Some(ui);

            // Initial visible demand on the active tab settles exactly one GET /api/panel-scripts.
            let mut tx = Tx::default();
            settle_initial_listing(&mut s, &http).await;
            assert!(s.panel_scripts.is_listed());
            assert!(s.panel_scripts.can_review());

            // Open the Extensions section.
            s.status_services.customize.popover_open = true;
            s.panel_scripts.section_open = true;
            panel_scripts::poll(&mut s, 1.0, &mut tx);

            // Open review on the active tab and poll repeatedly with a cached inactive tab present.
            let pkg = fixture_package();
            s.panel_scripts.review(pkg.clone());
            assert_eq!(
                s.panel_scripts.reviewed.as_ref().map(|p| p.id.as_str()),
                Some("test.design")
            );
            for _ in 0..8 {
                let mut ui = s.workspace.take().unwrap();
                let _ = poll_cached(&mut s, &mut ui, Some(1.0), &mut tx);
                s.workspace = Some(ui);
                panel_scripts::poll(&mut s, 1.0, &mut tx);
            }
            assert!(s.panel_scripts.is_listed());
            assert_eq!(
                s.panel_scripts.reviewed.as_ref().map(|p| p.id.as_str()),
                Some("test.design")
            );
            http.quiet().await;

            // Removal confirmation and ZIP picker also survive temporary observation parks.
            s.panel_scripts.ask_removal(&pkg);
            assert_eq!(
                s.panel_scripts.removal.as_ref().map(|(id, _)| id.as_str()),
                Some("test.design")
            );
            {
                let mut ui = s.workspace.take().unwrap();
                let _ = poll_cached(&mut s, &mut ui, Some(1.0), &mut tx);
                s.workspace = Some(ui);
            }
            assert_eq!(
                s.panel_scripts.removal.as_ref().map(|(id, _)| id.as_str()),
                Some("test.design")
            );
            panel_scripts::choose_zip(&mut s, &mut tx);
            assert!(s.panel_scripts.busy());
            {
                let mut ui = s.workspace.take().unwrap();
                let _ = poll_cached(&mut s, &mut ui, Some(1.0), &mut tx);
                s.workspace = Some(ui);
            }
            assert!(s.panel_scripts.busy());

            // An invalidation on the inactive tab marks only the inactive tab stale during
            // `poll_cached`, leaving the active tab listed and quiet.
            inactive_events
                .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
                .unwrap();
            {
                let mut ui = s.workspace.take().unwrap();
                let _ = poll_cached(&mut s, &mut ui, Some(1.0), &mut tx);
                s.workspace = Some(ui);
            }
            assert!(s.panel_scripts.busy());
            assert!(s.panel_scripts.is_listed());
            panel_scripts::poll(&mut s, 1.0, &mut tx);
            http.quiet().await;

            // A hidden tab disconnect during an active same-project conversation handoff must not
            // clear the active tab's `loading_from_connected_workspace` flag in either `poll_cached`
            // or `drain_inactive_for_close`, so the active stream's first `AgentHint(true)` does
            // not treat the handoff as a reconnect and refetch `/api/panel-scripts`.
            s.loading_from_connected_workspace = true;
            s.conversation_stream_connected = false;
            inactive_events.try_send(Event::ConnectionLost).unwrap();
            {
                let mut ui = s.workspace.take().unwrap();
                let _ = poll_cached(&mut s, &mut ui, Some(1.0), &mut tx);
                s.workspace = Some(ui);
            }
            assert!(s.loading_from_connected_workspace);
            inactive_events.try_send(Event::ConnectionLost).unwrap();
            let _ = drain_inactive_for_close(&mut s, 1);
            assert!(s.loading_from_connected_workspace);
            assert!(s.panel_scripts.busy());
            active_events.try_send(Event::AgentHint(true)).unwrap();
            crate::chat::events::poll_chat(&mut s, 64);
            assert!(s.conversation_stream_connected);
            assert!(s.panel_scripts.is_listed());
            panel_scripts::poll(&mut s, 1.0, &mut tx);
            http.quiet().await;

            // Confirm the inactive tab's cached `panel_scripts` actually absorbed its invalidation.
            let inactive_cache = s.workspace.as_mut().unwrap().entries[1]
                .cache
                .take()
                .unwrap();
            let mut restored_inactive = crate::init();
            inactive_cache.apply(&mut restored_inactive);
            assert!(!restored_inactive.panel_scripts.is_listed());

            // Real tab stashing (`Cache::take`) still forgets pending review, removal and import.
            let stashed = Cache::take(&mut s);
            stashed.apply(&mut s);
            assert!(!s.panel_scripts.busy());
            s.panel_scripts.review(pkg.clone());
            s.panel_scripts.ask_removal(&pkg);
            let stashed = Cache::take(&mut s);
            stashed.apply(&mut s);
            assert!(s.panel_scripts.reviewed.is_none());
            assert!(s.panel_scripts.removal.is_none());
        });
    }

    #[test]
    fn poll_cached_preserves_active_detached_panel_while_cache_take_closes_it() {
        let mut s = crate::init();
        let mut backend =
            crate::backend::Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));

        let mut pkg = fixture_package();
        pkg.enabled = true;
        pkg.permissions = vec!["session.context".into()];
        let modules = vec![(
            "init.js".to_owned(),
            "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('ok'); } };"
                .to_owned(),
        )];
        s.panel_scripts.start_for_test(&pkg, modules, &s.wake);
        s.panel_scripts.active = Some(pkg.id.clone());

        let mut tx = Tx::default();
        panel_scripts::detach_active(&mut s, &mut tx);
        assert!(s.panel_scripts.is_detached(&pkg.id));

        // Add a cached inactive tab and run both `poll_cached` and `drain_inactive_for_close`.
        let mut inactive = crate::init();
        let mut ui = Ui::new();
        ui.ready = true;
        let mut second = entry("tab-1".into(), Tab::Blank);
        second.cache = Some(Cache::take(&mut inactive));
        ui.entries.push(second);
        s.workspace = Some(ui);

        {
            let mut ui = s.workspace.take().unwrap();
            let _ = poll_cached(&mut s, &mut ui, Some(1.0), &mut tx);
            s.workspace = Some(ui);
        }
        assert!(
            s.panel_scripts.is_detached(&pkg.id),
            "poll_cached must not close the active tab's detached panel window"
        );
        let _ = drain_inactive_for_close(&mut s, 1);
        assert!(
            s.panel_scripts.is_detached(&pkg.id),
            "drain_inactive_for_close must not close the active tab's detached panel window"
        );

        // Switching away via `Cache::take` closes detached windows cleanly.
        let taken = Cache::take(&mut s);
        assert!(!taken.has_detached_panel_scripts_for_test());
        taken.apply(&mut s);
        assert!(!s.panel_scripts.is_detached(&pkg.id));
    }

    #[test]
    fn poll_cached_schedules_immediate_wake_when_hidden_tab_exhausts_budget() {
        use codenomad_client::content::TextEvent;
        use rune::{Env, Runtime};

        let mut inactive = crate::init();
        inactive.show_chat();
        inactive.phase = crate::Phase::Streaming;
        let row: crate::history::Row = crate::history::decode_message(&serde_json::json!({
            "id": "m_bg",
            "type": "assistant",
            "time": { "created": 1 },
            "content": [{ "type": "text", "text": "" }]
        }))
        .unwrap()
        .into();
        inactive.messages = vec![row];
        let (tx_in, rx_in) = bounded(32);
        inactive.incoming = Some(rx_in);
        for i in 0..10 {
            tx_in
                .try_send(Event::Text(
                    "m_bg".into(),
                    TextEvent::Delta {
                        ordinal: Some(0),
                        text: format!("[{i}]"),
                    },
                ))
                .unwrap();
        }
        tx_in.try_send(Event::Done).unwrap();

        let mut s = crate::init();
        let mut ui = Ui::new();
        ui.ready = true;
        let mut hidden = entry("tab-1".into(), Tab::Blank);
        hidden.cache = Some(Cache::take(&mut inactive));
        ui.entries.push(hidden);
        s.workspace = Some(ui);

        let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(false, 1.0));
        rt.poll = Some(crate::workspace::poll);

        // First poll drains only the 8-event hidden budget and schedules an immediate wake.
        rt.frame(1.0);
        assert!(
            rt.state.workspace.as_ref().unwrap().entries[1]
                .cache
                .as_ref()
                .unwrap()
                .is_session_working(),
            "first hidden-tab poll must preserve the 8-event budget before draining Event::Done"
        );
        assert!(
            rt.wake_deadline().is_some(),
            "exhausting a hidden tab's 8-event budget must schedule an immediate continuation wake"
        );

        // Follow-up poll drains the remaining 3 events (including Event::Done) and stops waking.
        rt.frame(0.02);
        assert!(
            !rt.state.workspace.as_ref().unwrap().entries[1]
                .cache
                .as_ref()
                .unwrap()
                .is_session_working(),
            "follow-up hidden-tab poll must drain Event::Done and clear Working state"
        );
        assert!(
            rt.wake_deadline().is_none(),
            "once hidden-tab queues are drained, poll_cached must not schedule another wake"
        );
        drop(tx_in);
    }
}
