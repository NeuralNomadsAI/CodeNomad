//! Session attachment, rebind transitions, and cold-preview hydration.
use super::{
    super::{
        Backend, Session, State, TextEdit, Tx,
        selection::{ColdHistory, PlacementProof, cold_from_proof},
    },
    listing::insert_opened_by_activity,
};
use crate::Phase;

#[derive(Clone, Copy)]
pub(super) struct BindTransitionInput {
    pub(super) is_launcher: bool,
    pub(super) active_matches_session: bool,
    pub(super) session_directory_changed: bool,
    pub(super) same_workspace: bool,
    pub(super) stream_offline: bool,
    pub(super) phase: Phase,
    pub(super) loading_from_connected_workspace: bool,
    pub(super) same_checkout_backend: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BindTransition {
    pub(super) same_session: bool,
    pub(super) changed_placement: bool,
    pub(super) was_connected_workspace: bool,
    pub(super) same_checkout: bool,
    pub(super) reset_reader: bool,
    pub(super) reset_session_surface: bool,
    pub(super) enter_loading_phase: bool,
}

/// Pure transition classifier for `bind_at` deciding surface reuse, reader reset,
/// connected-workspace checkout continuity, and loading phase transition.
pub(super) fn classify_bind_transition(input: BindTransitionInput) -> BindTransition {
    let same_session = !input.is_launcher && input.active_matches_session;
    let changed_placement = same_session && input.session_directory_changed;
    let was_connected_workspace = !same_session
        && input.same_workspace
        && !input.is_launcher
        && !input.stream_offline
        && (matches!(input.phase, Phase::Ready | Phase::Streaming)
            || (input.phase == Phase::Loading && input.loading_from_connected_workspace));
    let same_checkout = was_connected_workspace && input.same_checkout_backend;
    BindTransition {
        same_session,
        changed_placement,
        was_connected_workspace,
        same_checkout,
        reset_reader: !same_session || !input.same_workspace,
        reset_session_surface: !same_session || changed_placement,
        enter_loading_phase: !(same_session && input.phase == Phase::Reconnecting),
    }
}

/// Pure decision controlling whether recovered drafts should be adopted on bind.
pub(super) fn should_adopt_recovered(
    adopt_recovered: bool,
    pending: Option<(&str, Option<u64>)>,
    bound_session: &str,
    navigation_ticket: u64,
) -> bool {
    adopt_recovered
        || pending.is_some_and(|(id, expected_ticket)| {
            id == bound_session && expected_ticket.is_none_or(|ticket| ticket == navigation_ticket)
        })
}

pub(super) fn should_try_fast_tail(
    messages_empty: bool,
    has_unhydrated_preview: bool,
    has_empty_preview: bool,
) -> bool {
    (messages_empty || has_unhydrated_preview) && !has_empty_preview
}

pub(super) fn should_try_prefetched_page(
    messages_empty: bool,
    has_fast_tail_preview: bool,
    has_unhydrated_preview: bool,
    has_empty_preview: bool,
) -> bool {
    let upgrading_preview = has_fast_tail_preview || has_unhydrated_preview;
    (messages_empty || upgrading_preview) && !has_empty_preview
}

pub(crate) fn bind(
    s: &mut State,
    b: Backend,
    title: String,
    visit: Option<usize>,
    slug: &str,
    tx: &mut Tx,
) {
    bind_selected(s, b, title, visit, slug, None, tx);
}

pub(in crate::launcher) fn bind_selected(
    s: &mut State,
    b: Backend,
    title: String,
    visit: Option<usize>,
    slug: &str,
    cold: Option<ColdHistory>,
    tx: &mut Tx,
) {
    bind_at(s, b, title, visit, slug, None, false, cold, tx);
}

pub(in crate::launcher) fn bind_created(
    s: &mut State,
    b: Backend,
    title: String,
    slug: &str,
    proof: PlacementProof,
    tx: &mut Tx,
) {
    if let Some(l) = s.screen.launcher_mut() {
        l.search_results.invalidate();
    }
    bind_at(
        s,
        b,
        title,
        None,
        slug,
        None,
        true,
        cold_from_proof(proof),
        tx,
    );
    super::super::menus::touch_active_recent(s);
}

pub(crate) fn bind_restored(
    s: &mut State,
    b: Backend,
    title: String,
    slug: &str,
    proof: PlacementProof,
    tx: &mut Tx,
) {
    // A conversation on screen already holds its place: only one being opened reads it again.
    let shown =
        !s.screen.is_launcher() && crate::workspace::active_session(s) == Some(b.session.as_str());
    if !shown
        && proof.as_ref().is_some_and(|(fence, _)| !fence.is_current())
        && super::select::reread_restored(s, b.session.clone(), title.clone())
    {
        return;
    }
    bind_at(
        s,
        b,
        title,
        None,
        slug,
        None,
        false,
        cold_from_proof(proof),
        tx,
    );
}

pub(crate) fn bind_search(
    s: &mut State,
    b: Backend,
    title: String,
    slug: &str,
    message: String,
    proof: PlacementProof,
    tx: &mut Tx,
) {
    // This choice replaces a conversation still waiting to open.
    super::super::selection::cancel_opening(s, tx);
    let cold = cold_from_proof(proof);
    bind_at(s, b, title, None, slug, Some(message), false, cold, tx);
    super::super::menus::touch_active_recent(s);
}

#[allow(clippy::too_many_arguments)]
fn bind_at(
    s: &mut State,
    b: Backend,
    title: String,
    visit: Option<usize>,
    slug: &str,
    anchor: Option<String>,
    adopt_recovered: bool,
    cold: Option<ColdHistory>,
    tx: &mut Tx,
) {
    let transition = classify_bind_transition(BindTransitionInput {
        is_launcher: s.screen.is_launcher(),
        active_matches_session: crate::workspace::active_session(s) == Some(b.session.as_str()),
        session_directory_changed: s
            .transcript_display
            .messages
            .backend()
            .is_some_and(|old| old.session_directory != b.session_directory),
        same_workspace: s
            .transcript_display
            .scope()
            .is_some_and(|(base, ws, _)| base == b.base && ws == b.workspace),
        stream_offline: s.stream_offline,
        phase: s.phase,
        loading_from_connected_workspace: s.loading_from_connected_workspace,
        same_checkout_backend: s
            .transcript_display
            .messages
            .backend()
            .is_some_and(|old| old.same_checkout(&b)),
    });
    // The transcript on screen is of this session, in a folder a replaced server dropped.
    let reopened = transition.same_session
        && !transition.changed_placement
        && s.screen
            .launcher()
            .zip(s.transcript_display.scope())
            .is_some_and(|(l, (_, workspace, session))| {
                session == b.session && l.lost_project(workspace)
            });
    let pending_adopt = s
        .screen
        .launcher_mut()
        .and_then(|l| l.adopt_recovered_for.take());
    let should_adopt = should_adopt_recovered(
        adopt_recovered,
        pending_adopt
            .as_ref()
            .map(|(id, expected_ticket)| (id.as_str(), *expected_ticket)),
        &b.session,
        s.notifications.navigation_ticket(),
    );
    if let Some(l) = s.screen.launcher_mut() {
        l.moved_session = None;
        l.move_destination = None;
        l.visits
            .record(&b.session, visit, l.listed_sessions.contains(&b.session));
        let covered = if let Some((backend, project)) =
            l.connection.as_ref().zip(l.project.as_ref())
            && b.workspace == project.id
            && b.base == backend.base
            && let Some(previous) = backend.session_child_title(project, &b.session)
        {
            if previous != title {
                backend
                    .client
                    .rename_session_node(&project.id, &b.session, &title);
            }
            l.covered_by_tree(&b.session)
        } else {
            false
        };
        if covered {
            let before = l.sessions.len();
            l.sessions.retain(|row| row.id != b.session);
            if l.sessions.len() != before {
                l.bump_sessions_revision();
            }
        } else if let Some(row) = l
            .sessions
            .iter_mut()
            .chain(&mut l.linked.rows)
            .find(|row| row.id == b.session)
        {
            if row.title != title {
                row.title.clone_from(&title);
                l.bump_sessions_revision();
            }
        } else {
            insert_opened_by_activity(
                &mut l.sessions,
                Session {
                    id: b.session.clone(),
                    title: title.clone(),
                },
                l.connection.as_ref(),
                l.project.as_ref(),
            );
            l.finish_listing();
        }
    }
    if !transition.same_session
        && !s.screen.is_launcher()
        && let Some(agent) = s.agent.as_ref()
        && let Some((out_base, out_ws, out_ses)) = s.transcript_display.scope()
    {
        s.saved_form_drafts.save(out_base, out_ws, out_ses, agent);
    }
    if !transition.same_session {
        let hooks = s.transcript_display.launcher_hooks();
        (hooks.remember_snapshot)(s);
    }
    let draft = crate::workspace::bound_with_adopt_and_checkout(
        s,
        &b,
        should_adopt,
        transition.same_checkout,
    );
    let timeline_rebind = crate::timeline::rebind_state(s);
    let same_conversation = !s.surface_moved();
    if reopened {
        s.transcript_display
            .bind_reopened(&b.base, &b.workspace, &b.session);
    } else {
        s.transcript_display.bind(&b.base, &b.workspace, &b.session);
    }
    s.transcript_display.messages.seed_backend(b.clone());
    crate::timeline::restore_rebind_state(s, timeline_rebind);
    s.chat_title = title;
    // Seed the new reader's reading position only within the same conversation occurrence, which
    // includes its folder opened again after a replaced server.
    if transition.reset_reader && !reopened {
        s.reader = None;
    }
    if transition.reset_session_surface {
        if transition.same_checkout {
            if let Some(files) = &mut s.files {
                files.switch_session(&b);
            }
            if let Some(agent) = &mut s.agent {
                agent.switch_session(b.clone(), s.wake.clone());
                if let Some((drafts, reasons)) =
                    s.saved_form_drafts.take(&b.base, &b.workspace, &b.session)
                {
                    agent.restore_saved_drafts(drafts, reasons);
                }
            }
        } else {
            crate::files::bind(s, &b);
            s.agent = None;
        }
        s.attachments = Default::default();
        s.messages.clear();
        s.can_older = false;
    } else if let Some(agent) = &mut s.agent {
        // A restarted saved server gives the folder a new ID over the same connection.
        if reopened || !agent.uses_connection(&b) {
            agent.reauthenticate(
                crate::agent::start(b.clone(), s.wake.clone()),
                same_conversation,
            );
            crate::files::bind(s, &b);
        } else {
            // This is the same owned occurrence and session; the in-flight reply guard stays live.
            agent.mark_offline();
            if matches!(s.phase, Phase::Failed | Phase::Reconnecting) {
                crate::git::close_preview(s);
                if let Some(files) = &mut s.files {
                    files.close_reader();
                }
            }
        }
    } else if reopened || s.files.as_ref().is_none_or(|ui| !ui.uses_connection(&b)) {
        crate::files::bind(s, &b);
    } else if matches!(s.phase, Phase::Failed | Phase::Reconnecting) {
        crate::git::close_preview(s);
        if let Some(files) = &mut s.files {
            files.close_reader();
        }
    }
    // The same conversation keeps its field: focus, caret and undo history belong to it.
    if !transition.same_session {
        s.draft = TextEdit::new(draft);
    } else if s.draft.text != draft {
        s.draft.replace_text_recorded(draft);
    }
    s.composer.draft.restore_literal_marks(&mut s.draft);
    if transition.enter_loading_phase {
        s.phase = Phase::Loading;
    }
    s.loading_from_connected_workspace = transition.was_connected_workspace;
    if !transition.same_checkout {
        crate::git::online(s, false);
    }
    crate::git::connected_placed(s, &b, slug);
    crate::workspace::restore_files_mode(s);
    s.paging = false;
    s.history_error = false;
    s.history_detached = false;
    s.revision += 1;
    let fence = cold
        .as_ref()
        .filter(|cold| cold.selection)
        .map(|cold| cold.fence.clone());
    let initial_window = cold.as_ref().and_then(|cold| {
        let window = cold.window.as_ref()?;
        Some(codenomad_client::recovery::InitialWindow {
            stamp: cold.stamp.clone()?,
            response: window.reader.clone(),
            fence: window.fence.clone(),
        })
    });
    let cache_scope = cold.as_ref().and_then(|cold| {
        let project = s.screen.launcher()?.project.as_ref()?;
        crate::session_snapshot::Scope::new(&b, &project.path, cold.stamp.as_deref()?)
    });
    let filter_header = crate::settings::window_filter_header(s);
    b.set_window_filter(filter_header.clone());
    let bound_for_tail = b.clone();
    let searched = anchor.is_some();
    let restored_bookmark = crate::transport::start_bound_prepared(
        s,
        b,
        anchor,
        transition.same_checkout,
        fence,
        initial_window,
        |s| {
            // A message asked for wins over the saved place: only the scope is kept, to record the next.
            if searched
                && let Some(reader) = &mut s.reader
                && let Some(cold) = &cold
            {
                reader.snapshot_scope = cache_scope
                    .clone()
                    .map(|scope| Box::new((scope, cold.fence.clone())));
            }
            let place = hydrate_cold_preview(
                s,
                cold.filter(|_| !searched),
                cache_scope,
                filter_header.as_deref(),
                &bound_for_tail,
            );
            // Bound without the proof of a click (history navigation, a move, a rebind): the read
            // which bound it proved its history all the same. Without a scope nothing is recorded.
            if let Some(reader) = &mut s.reader
                && reader.snapshot_scope.is_none()
                && let Some(project) = s.screen.launcher().and_then(|l| l.project.as_ref())
                && project.id == bound_for_tail.workspace
                && let Some((fence, stamp)) = bound_for_tail.read_proof()
                && let Some(scope) =
                    crate::session_snapshot::Scope::new(&bound_for_tail, &project.path, &stamp)
            {
                reader.snapshot_scope = Some(Box::new((scope, fence)));
            }
            let restored_bookmark = place
                .as_ref()
                .filter(|(_, shown)| *shown)
                .map(|(bookmark, _)| bookmark.clone());
            if let Some((bookmark, shown)) = place
                && let Some(reader) = &mut s.reader
            {
                // A rebind of the conversation on screen keeps the position read there.
                if !transition.same_session {
                    reader.resume_place(bookmark, s.transcript_display.reading(), shown);
                } else if shown {
                    reader.anchor_in_place(bookmark);
                }
            }
            restored_bookmark
        },
    );
    if let Some(bookmark) = &restored_bookmark {
        s.transcript_display
            .reading_mut()
            .apply_restored(bookmark, s.revision, false);
    }
    s.show_chat();
    crate::workspace::capture(s);
    if !transition.same_session {
        tx.instant();
        if let Some(bookmark) = &restored_bookmark {
            bookmark.restore(tx);
        } else {
            tx.scroll_to_bottom_instant("history");
        }
    }
}

fn hydrate_cold_preview(
    s: &mut State,
    mut cold: Option<ColdHistory>,
    cache_scope: Option<crate::session_snapshot::Scope>,
    filter_header: Option<&str>,
    bound_for_tail: &Backend,
) -> Option<(crate::session_snapshot::Bookmark, bool)> {
    let hooks = s.transcript_display.launcher_hooks();
    let may_restore = s
        .workspace
        .as_ref()
        .is_none_or(|ui| ui.transcript_cache_readable());
    // The saved place, and whether the rows shown here hold it.
    let mut place: Option<(crate::session_snapshot::Bookmark, bool)> = None;
    let mut moved = false;
    // Rows known to be cut at a staged undo: a vouched copy, the last messages, the prefetched page.
    let mut cut = false;
    let cached_snapshot = if may_restore
        && cold.is_some()
        && let Some(scope) = &cache_scope
    {
        let hit = s.session_snapshots.get_for_filter(scope, filter_header);
        if hit.is_none() {
            moved = s.session_snapshots.invalidate_mismatched_placement(scope);
        }
        hit
    } else {
        None
    };
    let disk_skip = cached_snapshot.as_ref().map_or(0, |(snapshot, _)| {
        if snapshot.hydrated {
            0
        } else {
            (hooks.tail_start_for_visible_rows)(s, &snapshot.messages, hooks.first_draw_rows)
        }
    });
    let vouched = cached_snapshot.is_some()
        && cache_scope
            .as_ref()
            .is_some_and(|scope| s.session_snapshots.vouches(scope));
    // Binding is nothing better than the rows already on screen for this conversation: they stay
    // when no copy can be read for the bound scope, unless another placement is proven.
    let boundary = cold.as_ref().and_then(|cold| cold.revert_boundary.clone());
    // The list read before the click and the session agree on the undo: the copy ends before it.
    let undone = boundary.is_some() && cold.as_ref().is_some_and(|cold| cold.undo == boundary);
    let cached_snapshot = cached_snapshot.or_else(|| {
        let mut shown = cold.as_mut()?.shown.take()?;
        // Last messages painted before the session was read may hold what is undone.
        if !shown.hydrated && boundary.as_deref().is_some_and(|id| !shown.cut_at_undo(id)) {
            return None;
        }
        // That undo is then why the placement differs.
        (may_restore && (!moved || undone)).then_some((shown, true))
    });
    // The rows of another placement are gone, where the conversation was read is not.
    let cached_snapshot = cached_snapshot.or_else(|| {
        let scope = cache_scope.as_ref().filter(|_| moved)?;
        s.session_snapshots.get_for_filter(scope, filter_header)
    });
    if let Some(reader) = &mut s.reader
        && let Some(cold) = &mut cold
    {
        if cold.selection {
            reader.prioritize_first_draw();
        }
        if let Some((snapshot, current)) = cached_snapshot {
            let lost = !current || !cold.fence.is_current();
            if let crate::session_snapshot::Bookmark::Message { .. } = snapshot.bookmark {
                place = Some((snapshot.bookmark.clone(), false));
            }
            if !lost && !snapshot.holds_place() {
                // Other messages painted first would jump: the history around the place is read.
                (cold.window, cold.fast_tail) = (None, None);
            } else if snapshot.hydrated && snapshot.messages.is_empty() && !snapshot.can_older {
                // Only a conversation known to be empty says so.
                if current && reader.mark_cached_empty_preview(cold.fence.clone()) {
                    s.messages.clear();
                    s.can_older = false;
                    reader.cached_context_avail = snapshot.avail_tokens;
                }
            } else if !snapshot.messages.is_empty()
                && if lost {
                    reader.mark_lost_preview(&cold.fence, snapshot.hydrated)
                } else if snapshot.hydrated {
                    reader.mark_cached_preview(cold.fence.clone())
                } else {
                    reader.mark_unhydrated_cached_preview(cold.fence.clone())
                }
            {
                cut = undone || vouched && !lost;
                if let Some((_, shown)) = &mut place {
                    *shown = snapshot.holds_place();
                }
                let skip = disk_skip;
                // An older page kept in memory has messages after it.
                reader.set_history_gap(snapshot.ends_early);
                s.history_detached = snapshot.ends_early;
                s.messages = snapshot.messages.into_iter().skip(skip).collect();
                s.can_older = snapshot.can_older || skip > 0;
                reader.cached_context_avail = snapshot.avail_tokens;
            }
        }
        reader.snapshot_scope = cache_scope.map(|scope| Box::new((scope, cold.fence.clone())));
        // A copy held in memory skipped the read of the last messages, then was not shown.
        if cold.selection
            && cold.fast_tail.is_none()
            && bound_for_tail.client.supports("history-prefetch")
            && !bound_for_tail.client.has_unattested_stream_drop()
            && s.messages.is_empty()
            && !reader.has_empty_preview()
        {
            reader.want_last_messages();
        }
    }
    if let Some(cold) = cold {
        let mut reader = s.reader.take();
        if let Some(reader_mut) = reader.as_mut() {
            if let (Some(stamp), Some(window)) = (cold.stamp, cold.window) {
                let (display, fence) = window.into_display_parts();
                reader_mut.prefetch(stamp, display, fence);
            }
            if should_try_fast_tail(
                s.messages.is_empty(),
                reader_mut.has_unhydrated_preview(),
                reader_mut.has_empty_preview(),
            ) && let Some(fast_tail) = cold.fast_tail
            {
                let (response, fence) = fast_tail.into_parts();
                reader_mut.prefetch_fast_tail(response, fence, cold.revert_boundary);
                if let Some((rows, has_older)) =
                    reader_mut.take_fast_tail(bound_for_tail, &s.wake, |rows| {
                        rows.iter()
                            .any(|row| (hooks.row_has_visible_content)(s, row))
                    })
                {
                    cut = true;
                    s.messages = rows;
                    s.can_older = has_older;
                    s.transcript_display
                        .reading_mut()
                        .note_content_layout_change();
                }
            }
            let upgrading_preview =
                reader_mut.has_fast_tail_preview() || reader_mut.has_unhydrated_preview();
            if should_try_prefetched_page(
                s.messages.is_empty(),
                reader_mut.has_fast_tail_preview(),
                reader_mut.has_unhydrated_preview(),
                reader_mut.has_empty_preview(),
            ) && let Some(page) = reader_mut.take_prefetched()
            {
                let (rows, can_older) = if upgrading_preview {
                    (page.rows, page.older.is_some())
                } else {
                    let first_rows = hooks.first_draw_rows;
                    let mut rows = page.rows;
                    if reader_mut.awaiting_first_draw().is_some() && rows.len() > first_rows {
                        let start = (hooks.tail_start_for_visible_rows)(s, &rows, first_rows);
                        if start > 0 {
                            rows = rows.split_off(start);
                            (rows, true)
                        } else {
                            (rows, page.older.is_some())
                        }
                    } else {
                        (rows, page.older.is_some())
                    }
                };
                cut = true;
                s.messages = rows;
                s.can_older = can_older;
                s.transcript_display.note_session_candidates_changed();
                s.transcript_display
                    .reading_mut()
                    .note_content_layout_change();
            }
        }
        s.reader = reader;
        // The undo row is not among cut rows, so it cannot prove their order.
        if cut && !s.messages.is_empty() {
            s.transcript_display.messages.admit_preview(&s.messages);
        }
    }
    place
}

#[cfg(target_arch = "wasm32")]
pub(in crate::launcher) fn attach(s: &mut State, b: Backend) {
    crate::transport::start_bound(s, b);
}
