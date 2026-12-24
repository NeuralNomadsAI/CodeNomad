use super::{
    FAVORITES_MAX_RETRY_ATTEMPTS, MAX_AUTO_BYTES, MAX_AUTO_PAGES,
    actions::{apply_deleted_session, apply_renamed_title, leave_deleted_conversation},
    active_scope, cursor_fingerprint, deletion, favorites_retry_delay,
    filters::{
        archive_changed, close_filter_bar, expand_active_branches, expand_ancestors_for_active,
        prune_filtered_selection, save_expansion,
    },
    scope_key,
};
use crate::{
    State,
    backend::Backend,
    platform,
    shell::{
        handle_unauthorized,
        notifications::{self, Category},
    },
    strings::{locale, t},
    workspace,
};
use codenomad_client::{
    TryRecvError, bounded,
    session_actions::{FavoritesReadError, classify_favorites_read_error, is_unauthorized},
};
use rune::Tx;
use rune_theme_codenomad::catalogue;
use std::collections::HashSet;

fn favorites_offline(s: &State) -> bool {
    if s.stream_offline || crate::launcher::disconnected::is_open(s) {
        return true;
    }
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    s.screen.launcher().is_some_and(|l| {
        (l.workspace_stream_generation > 0 && l.workspace_stream_generation % 2 == 0)
            || l.catalogue_watch.as_ref().is_some_and(|w| w.is_offline())
    })
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;

    // Keep focused row synchronized across all 6 inline action keys without editing launcher/mod.rs.
    let next_focus = tx
        .focused()
        .and_then(crate::shell::sidebar::parse_row_focus_id)
        .map(str::to_owned);
    if s.session_actions.focused_row != next_focus {
        s.session_actions.focused_row = next_focus;
        changed = true;
    }

    changed |= s
        .screen
        .launcher()
        .and_then(|l| l.catalogue_watch.as_ref())
        .is_some_and(|w| w.take_quota_waits_changed());

    // Reconcile scope against active connected project.
    let current = active_scope(s);
    let next_key = current.as_ref().map(|(b, p, g)| scope_key(b, p, *g));
    if s.session_actions.scope_key != next_key {
        s.session_actions.reset_scope(next_key);
        if s.session_actions.expanded.is_empty()
            && let Some((_, project, _)) = &current
            && let Some((_, saved)) = workspace::active_workspace(s)
            && saved.workspace_id.as_deref() == Some(project.id.as_str())
        {
            s.session_actions.expanded = saved.view.expanded_session_ids.iter().cloned().collect();
        }
        let mut parked = std::mem::take(&mut s.session_actions.expanded_by_project);
        parked.retain(|(_, id), _| workspace::contains_project(s, id));
        s.session_actions.expanded_by_project = parked;
        changed = true;
    }
    let expansion_version = s.session_actions.expanded_version;

    if s.screen.launcher().is_none_or(|l| !l.show_search) {
        changed |= close_filter_bar(s);
    } else if !s.shell.visible(0) {
        changed |= s.session_actions.filters.close_menus();
    }

    // Dismiss open modals if input scope changed.
    if s.session_actions
        .rename
        .as_ref()
        .is_some_and(|d| !s.current_scope(&d.scope))
    {
        s.session_actions.rename = None;
        changed = true;
    }
    if s.session_actions
        .delete_confirm
        .as_ref()
        .is_some_and(|d| !s.current_scope(&d.scope))
    {
        s.session_actions.delete_confirm = None;
        changed = true;
    }

    let mut unauthorized_backend: Option<Backend> = None;

    // Poll in-flight favorites read BEFORE checking invalidations and dispatching so a
    // cross-window `storage.stateChanged` arriving mid-read immediately triggers the
    // coalesced trailing refresh on the same poll, and transient failures schedule their
    // `tx.wake_after(remaining)` timer in the dispatch block below.
    let fav_read_outcome = s
        .session_actions
        .favorites_read
        .as_ref()
        .map(|(_, rx)| rx.try_recv());
    if let Some(outcome) = fav_read_outcome {
        match outcome {
            Ok(Ok(snap)) => {
                s.session_actions.favorites_read = None;
                s.session_actions.reset_favorites_retry();
                changed |= s.session_actions.apply_favorites(snap);
            }
            Ok(Err(FavoritesReadError::Unauthorized)) => {
                // Do not set `favorites_refresh_needed` or clear backoff: on wasm32,
                // `handle_unauthorized` only observes pairing without clearing `active_scope`,
                // so re-queuing would spin in an unbounded 401 loop. Re-auth resets scope
                // (or reconnects `CatalogueWatch`).
                let backend = s.session_actions.favorites_read.take().map(|(b, _)| b);
                s.session_actions.favorites_refresh_needed = false;
                s.session_actions.favorites_retry_after = None;
                unauthorized_backend = unauthorized_backend.or(backend);
            }
            Ok(Err(FavoritesReadError::Permanent)) => {
                // Non-transient HTTP errors (400/403/404, etc.) and parse errors park until
                // `CatalogueWatch::reconnected()`, `storage.stateChanged`, or explicit demand/scope change.
                s.session_actions.favorites_read = None;
                s.session_actions.favorites_retry_after = None;
            }
            Ok(Err(FavoritesReadError::Transient)) | Err(TryRecvError::Closed) => {
                s.session_actions.favorites_read = None;
                if s.session_actions.favorites_retry_attempts < FAVORITES_MAX_RETRY_ATTEMPTS {
                    let delay = favorites_retry_delay(s.session_actions.favorites_retry_attempts);
                    s.session_actions.favorites_retry_attempts =
                        s.session_actions.favorites_retry_attempts.saturating_add(1);
                    s.session_actions.favorites_refresh_needed = true;
                    s.session_actions.favorites_retry_after =
                        Some(codenomad_client::runtime::Instant::now() + delay);
                } else {
                    s.session_actions.favorites_refresh_needed = false;
                    s.session_actions.favorites_retry_after = None;
                }
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    // Cross-window favorites updates arrive via `storage.stateChanged` (`owner: "sessionFavorites"` or `"*"`)
    // as well as `CatalogueWatch::reconnected()` and `invalidate_all()`.
    if unauthorized_backend.is_none()
        && s.screen
            .launcher()
            .and_then(|l| l.catalogue_watch.as_ref())
            .is_some_and(|w| w.take_session_favorites_changed())
    {
        s.session_actions.request_favorites_refresh();
    }

    // Trigger initial authoritative favorites read (or bounded retry / cross-window refresh)
    // once per connected workspace scope while online and the sessions sidebar is visible.
    let sidebar_visible = s.shell.visible(0);
    let sidebar_has_rows = sidebar_visible
        && s.screen.launcher().is_some_and(|l| {
            !l.sessions.is_empty() || !l.linked.rows.is_empty() || !l.search_results.rows.is_empty()
        });
    let should_read_favorites = (sidebar_has_rows
        && !s.session_actions.favorites_ready
        && !s.session_actions.favorites_attempted)
        || (s.session_actions.favorites_refresh_needed
            && sidebar_visible
            && (sidebar_has_rows || s.session_actions.favorites_ready));
    let now_instant = codenomad_client::runtime::Instant::now();
    let retry_remaining = s
        .session_actions
        .favorites_retry_after
        .and_then(|at| at.checked_duration_since(now_instant))
        .filter(|remaining| !remaining.is_zero());
    if let Some((backend, project, _)) = current.as_ref()
        && unauthorized_backend.is_none()
        && !favorites_offline(s)
        && should_read_favorites
        && s.session_actions.favorites_read.is_none()
    {
        if let Some(remaining) = retry_remaining {
            tx.wake_after(remaining);
        } else {
            s.session_actions.favorites_attempted = true;
            s.session_actions.favorites_refresh_needed = false;
            s.session_actions.favorites_retry_after = None;
            let reconcile = !s.session_actions.favorites_ready;
            let (done_tx, done_rx) = bounded(1);
            let wake = s.wake.clone();
            let req_backend = backend.clone();
            let req_project = project.clone();
            platform::spawn(async move {
                let result = req_backend
                    .read_session_favorites(&req_project, reconcile)
                    .await
                    .map_err(|err| classify_favorites_read_error(err.as_ref()));
                let _ = done_tx.send(result).await;
                wake();
            });
            s.session_actions.favorites_read = Some((backend.clone(), done_rx));
        }
    }

    // Poll favorite writes.
    let mut fav_failed = false;
    let mut remaining_fav = Vec::new();
    let writes = std::mem::take(&mut s.session_actions.favorite_writes);
    for (id, backend, rx) in writes {
        match rx.try_recv() {
            Ok(Ok(snap)) => {
                s.session_actions.favorites_pending.remove(&id);
                changed |= s.session_actions.apply_favorites(snap);
            }
            Ok(Err(true)) => {
                s.session_actions.favorites_pending.remove(&id);
                unauthorized_backend = unauthorized_backend.or(Some(backend));
                changed = true;
            }
            Ok(Err(false)) | Err(TryRecvError::Closed) => {
                s.session_actions.favorites_pending.remove(&id);
                fav_failed = true;
                changed = true;
            }
            Err(TryRecvError::Empty) => remaining_fav.push((id, backend, rx)),
        }
    }
    s.session_actions.favorite_writes = remaining_fav;
    if fav_failed {
        notifications::emit_outcome(
            s,
            Category::Sessions,
            None,
            t("sessionList.favorite.error"),
            true,
        );
    }

    // Poll rename flight.
    let rename_outcome = s
        .session_actions
        .rename
        .as_mut()
        .and_then(|d| d.flight.as_ref().map(|rx| rx.try_recv()));
    if let Some(outcome) = rename_outcome {
        match outcome {
            Ok(Ok(next_title)) => {
                let done = s.session_actions.rename.take();
                if let Some(d) = done {
                    apply_renamed_title(s, &d.session_id, &next_title);
                    if let Some(target) = d.return_focus {
                        tx.return_focus(target, tx.focus_visible());
                    }
                }
                changed = true;
            }
            Ok(Err(true)) => {
                let backend = s.session_actions.rename.take().map(|d| d.backend);
                unauthorized_backend = unauthorized_backend.or(backend);
                changed = true;
            }
            Ok(Err(false)) | Err(TryRecvError::Closed) => {
                if let Some(d) = s.session_actions.rename.as_mut() {
                    d.submitting = false;
                    d.flight = None;
                }
                notifications::emit_outcome(
                    s,
                    Category::Sessions,
                    None,
                    t("sessionList.rename.error"),
                    true,
                );
                changed = true;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    // Poll archive/restore writes.
    let mut archive_errors: Vec<bool> = Vec::new();
    let mut remaining_arch = Vec::new();
    let arch_writes = std::mem::take(&mut s.session_actions.archive_writes);
    for (id, archived, backend, rx) in arch_writes {
        match rx.try_recv() {
            Ok(Ok(())) => {
                s.session_actions.archiving.remove(&id);
                archive_changed(s, &id, archived);
                workspace::schedule_catalogue_refresh(s);
                changed = true;
            }
            Ok(Err(true)) => {
                s.session_actions.archiving.remove(&id);
                unauthorized_backend = unauthorized_backend.or(Some(backend));
                changed = true;
            }
            Ok(Err(false)) | Err(TryRecvError::Closed) => {
                s.session_actions.archiving.remove(&id);
                archive_errors.push(archived);
                changed = true;
            }
            Err(TryRecvError::Empty) => remaining_arch.push((id, archived, backend, rx)),
        }
    }
    s.session_actions.archive_writes = remaining_arch;
    for archived in archive_errors {
        notifications::emit_outcome(
            s,
            Category::Sessions,
            None,
            t(if archived {
                "sessionList.archive.error"
            } else {
                "sessionList.restore.error"
            }),
            true,
        );
    }

    // Poll delete writes.
    let mut single_delete_failed = Vec::new();
    let mut delete_failed = false;
    let mut deleted = Vec::new();
    let mut remaining_del = Vec::new();
    for mut write in std::mem::take(&mut s.session_actions.delete_writes) {
        let outcome = match write.outcome.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Closed) => super::DeleteOutcome::Failed,
            Err(TryRecvError::Empty) => {
                remaining_del.push(write);
                continue;
            }
        };
        changed = true;
        match outcome {
            super::DeleteOutcome::Deleted => deleted.push(write),
            super::DeleteOutcome::Unknown => {
                deletion::ask_again(s, &mut write);
                remaining_del.push(write);
            }
            // The row comes back: nothing of it was erased.
            outcome => {
                s.session_actions.deleting.remove(&write.id);
                s.session_actions.deleting_subtrees.remove(&write.id);
                match outcome {
                    super::DeleteOutcome::Unauthorized => {
                        unauthorized_backend = unauthorized_backend.or(Some(write.backend));
                    }
                    super::DeleteOutcome::Failed => {
                        delete_failed = true;
                        if write.bulk {
                            s.session_actions.bulk_delete_failed += 1;
                        } else {
                            single_delete_failed.push(write.title);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    s.session_actions.delete_writes = remaining_del;
    for write in deleted {
        s.session_actions.deleting.remove(&write.id);
        apply_deleted_session(s, &write.backend, &write.project.id, &write.id, tx);
    }
    changed |= leave_deleted_conversation(s, tx);
    if s.session_actions.delete_refresh_pending && s.session_actions.deleting.is_empty() {
        s.session_actions.delete_refresh_pending = false;
        if let Some(l) = s.screen.launcher_mut() {
            l.search_results.invalidate();
        }
        workspace::schedule_catalogue_refresh(s);
    }
    if delete_failed {
        // The list read settles what the failure leaves open.
        workspace::schedule_catalogue_refresh(s);
    }
    for title in single_delete_failed {
        notifications::emit_outcome(
            s,
            Category::Sessions,
            Some(title).filter(|title| !title.is_empty()),
            t("sessionList.delete.error"),
            true,
        );
    }
    // One notice for a batch, once all its deletions have ended.
    if s.session_actions.bulk_delete_failed > 0
        && !s.session_actions.delete_writes.iter().any(|w| w.bulk)
    {
        let failed = std::mem::take(&mut s.session_actions.bulk_delete_failed);
        let count_text = failed.to_string();
        let message = catalogue::format(
            locale(),
            if failed == 1 {
                "sessionList.bulkDelete.error.one"
            } else {
                "sessionList.bulkDelete.error.other"
            },
            &[("count", &count_text)],
        );
        notifications::emit_outcome(s, Category::Sessions, None, message, true);
    }
    // Non-blocking background pagination (never sets `l.pending` or locks the sidebar).
    let current_epoch = s.screen.launcher().map_or(0, |l| l.listing_epoch);
    if s.session_actions.auto_page_epoch != current_epoch {
        s.session_actions.auto_page_epoch = current_epoch;
        s.session_actions.auto_page = None;
        s.session_actions.auto_page_halted = false;
        s.session_actions.auto_page_seen_cursors.clear();
        s.session_actions.auto_page_count = 0;
    }

    let page_outcome = s
        .session_actions
        .auto_page
        .as_ref()
        .map(|(_, _, _, _, _, _, rx)| rx.try_recv());
    if let Some(outcome) = page_outcome {
        match outcome {
            Ok(Ok(mut page)) => {
                if let Some((pid, gen_id, epoch, cursor, _, _, _)) =
                    s.session_actions.auto_page.take()
                {
                    let scope_matches =
                        active_scope(s).is_some_and(|(_, p, g)| p.id == pid && g == gen_id);
                    let selected = workspace::active_session(s).map(str::to_owned);
                    let mut note_present = None;
                    if scope_matches
                        && let Some(l) = s.screen.launcher_mut()
                        && l.listing_epoch == epoch
                        && l.next.as_deref() == Some(cursor.as_str())
                    {
                        let mut existing: HashSet<String> =
                            l.sessions.iter().map(|r| r.id.clone()).collect();
                        let mut bytes: usize =
                            l.sessions.iter().map(|r| r.id.len() + r.title.len()).sum();
                        let mut hit_byte_cap = false;
                        let mut bounded_rows = Vec::with_capacity(page.rows.len());
                        for row in page.rows {
                            let row_bytes = row.id.len() + row.title.len();
                            if bytes.saturating_add(row_bytes) > MAX_AUTO_BYTES {
                                hit_byte_cap = true;
                                break;
                            }
                            if existing.insert(row.id.clone()) {
                                bytes = bytes.saturating_add(row_bytes);
                            }
                            bounded_rows.push(row);
                        }
                        page.rows = bounded_rows;
                        if hit_byte_cap {
                            page.next = None;
                        }
                        let listed_ids =
                            l.apply_background_page(&cursor, page, selected.as_deref());
                        if !l.authentication_required && !listed_ids.is_empty() {
                            note_present = Some(listed_ids);
                        }
                        s.session_actions.auto_page_count += 1;
                        if let Some(next) = l.next.as_deref() {
                            let fp = cursor_fingerprint(next);
                            if hit_byte_cap
                                || s.session_actions.auto_page_seen_cursors.contains(&fp)
                                || s.session_actions.auto_page_count >= MAX_AUTO_PAGES
                                || bytes >= MAX_AUTO_BYTES
                            {
                                l.next = None;
                                s.session_actions.auto_page_halted = true;
                            }
                        } else if hit_byte_cap {
                            s.session_actions.auto_page_halted = true;
                        } else {
                            s.session_actions.auto_page_seen_cursors.clear();
                            s.session_actions.auto_page_count = 0;
                        }
                        changed = true;
                    }
                    if let Some(ids) = note_present {
                        workspace::note_restored_draft_sessions_present(s, &ids);
                    }
                }
            }
            Ok(Err(true)) => {
                let backend = s
                    .session_actions
                    .auto_page
                    .take()
                    .map(|(_, _, _, _, b, _, _)| b);
                s.session_actions.auto_page_halted = true;
                unauthorized_backend = unauthorized_backend.or(backend);
                changed = true;
            }
            Ok(Err(false)) | Err(TryRecvError::Closed) => {
                // Keep all already-loaded rows usable, surface list error + Retry, and halt auto-paging.
                if let Some((pid, gen_id, epoch, _, _, _, _)) = s.session_actions.auto_page.take() {
                    let scope_matches =
                        active_scope(s).is_some_and(|(_, p, g)| p.id == pid && g == gen_id);
                    if scope_matches
                        && let Some(l) = s.screen.launcher_mut()
                        && l.listing_epoch == epoch
                    {
                        l.error = Some("rune.list_error");
                    }
                }
                s.session_actions.auto_page_halted = true;
                changed = true;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    if s.session_actions.auto_page.is_none()
        && s.screen.launcher().is_some_and(|l| l.next.is_none())
    {
        s.session_actions.auto_page_halted = false;
        s.session_actions.auto_page_seen_cursors.clear();
        s.session_actions.auto_page_count = 0;
    }

    if s.session_actions.auto_page.is_none()
        && !s.session_actions.auto_page_halted
        && workspace::input_ready(s)
        && !workspace::catalogue_refresh_in_flight(s)
        && let Some((backend, project, generation)) = active_scope(s)
        && let Some((cursor, bytes, epoch)) = s.screen.launcher().and_then(|l| {
            (!l.pending
                && !l.authentication_required
                && l.error.is_none()
                && l.can_page()
                && !(l.show_search && !l.search.text.trim().is_empty()))
            .then(|| {
                let cursor = l.next.clone()?;
                let bytes: usize = l.sessions.iter().map(|r| r.id.len() + r.title.len()).sum();
                Some((cursor, bytes, l.listing_epoch))
            })
            .flatten()
        })
    {
        let fp = cursor_fingerprint(&cursor);
        if s.session_actions.auto_page_count >= MAX_AUTO_PAGES
            || bytes >= MAX_AUTO_BYTES
            || !s.session_actions.auto_page_seen_cursors.insert(fp)
        {
            if let Some(l) = s.screen.launcher_mut() {
                l.next = None;
            }
            s.session_actions.auto_page_halted = true;
        } else {
            let (done_tx, done_rx) = bounded(1);
            let (cancel_tx, cancel_rx) = bounded(1);
            let req_backend = backend.clone();
            let req_project = project.clone();
            let req_cursor = cursor.clone();
            let reads = s.reads.clone();
            let wake = s.wake.clone();
            platform::spawn(async move {
                let work = async {
                    let _permit = reads.background(&cancel_rx).await?;
                    Some(
                        req_backend
                            .sessions(&req_project, Some(&req_cursor))
                            .await
                            .map_err(|err| is_unauthorized(err.as_ref())),
                    )
                };
                if let Some(Some(result)) =
                    codenomad_client::runtime::until_closed(&done_tx, work).await
                {
                    let _ = done_tx.send(result).await;
                    wake();
                }
            });
            s.session_actions.auto_page = Some((
                project.id, generation, epoch, cursor, backend, cancel_tx, done_rx,
            ));
            changed = true;
        }
    }

    if let Some(backend) = unauthorized_backend {
        handle_unauthorized(s, &backend);
    }

    // Expand ancestor rows when navigating directly to a sub-session.
    if let Some(l) = s.screen.launcher_mut() {
        changed |= l.reconcile_tree();
    }
    changed |= expand_ancestors_for_active(s);
    changed |= expand_active_branches(s);
    if s.session_actions.expanded_version != expansion_version {
        save_expansion(s);
    }
    if changed {
        prune_filtered_selection(s);
    }

    changed
}
