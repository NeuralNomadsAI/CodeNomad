//! Direct channel background polling, response reconciliation, and read-receipt dispatch.
use super::{
    InFlightList, InFlightRead, InFlightThread, View, active_backend, invalidate, open_from_push,
};
use crate::{State, platform};
use codenomad_client::{
    TryRecvError, bounded,
    direct::{
        self, DeliveryStatus, DirectMessage, DirectThread, DirectThreadSummary, Error, MessageKind,
        Sender,
    },
    push,
};
use rune::Tx;

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = super::window::sync(s, tx);
    #[cfg(target_arch = "wasm32")]
    {
        crate::platform::push_web::install_listener(&s.wake);
        if crate::platform::pairing::required(s) {
            crate::platform::push_web::clear_route_queue();
            s.shell.direct.pending_push_route = None;
        } else if let Some(token) = crate::platform::push_web::take_route_token() {
            s.shell.direct.pending_push_route = Some(token);
            s.shell.direct.push_tapped = Some(codenomad_client::runtime::Instant::now());
        }
    }

    // 1. Track bound backend switches and reset stale state before applying pending SSE updates.
    // The sign-in screen has no server: nothing of the former one stays usable there.
    let signed_out = s.screen.launcher().is_some_and(|l| l.signed_out());
    if signed_out && s.shell.direct.opened {
        super::view::close(s, tx);
        changed = true;
    }
    let current = active_backend(s).filter(|_| !signed_out);
    let same = match (&s.shell.direct.bound, &current) {
        (None, None) => true,
        (Some(a), Some(b)) => a.client.same_connection(&b.client),
        _ => false,
    };
    if !same {
        // Words said but not acknowledged return to their field.
        for (tid, flight) in std::mem::take(&mut s.shell.direct.send_in_flight) {
            if let Some(sent) = flight.spoken {
                super::talk::keep_unsent(s, &tid, sent);
            }
        }
        super::talk::end(s);
        let same_server = s
            .shell
            .direct
            .bound
            .as_ref()
            .zip(current.as_ref())
            .is_some_and(|(a, b)| a.same_server(b));
        if same_server {
            s.shell.direct.renew_backend(current.clone());
        } else {
            s.shell.direct.reset_for_backend(current.clone());
            s.direct_call.clear_memory();
        }
        s.direct_call.dismiss();
        changed = true;
    }

    changed |= super::call::poll(s);
    changed |= super::files::poll(s);
    changed |= super::images::poll(s);

    let updates = crate::settings::take_direct_updates(s, current.as_ref());
    if updates.full {
        invalidate(s, None);
    } else {
        for tid in &updates.threads {
            invalidate(s, Some(tid));
        }
    }

    let generation = s.shell.direct.generation;

    // 2. Drain completed list fetch.
    if let Some(flight) = s.shell.direct.list_in_flight.take() {
        match flight.rx.try_recv() {
            Ok(Ok(mut threads)) if flight.generation == generation => {
                sort_summaries(&mut threads);
                s.shell.direct.threads = threads;
                s.shell.direct.prune_to_live_threads();
                s.shell.direct.list_loaded = true;
                s.shell.direct.list_error = false;
                s.shell.direct.alerts.listed = Some(generation);
                changed = true;
            }
            Ok(Err(err)) if flight.generation == generation => {
                if err == Error::Unauthorized
                    && let Some(backend) = current.as_ref()
                {
                    crate::shell::handle_unauthorized(s, backend);
                }
                s.shell.direct.list_error = true;
                changed = true;
            }
            Ok(_) => {}
            Err(TryRecvError::Empty) => s.shell.direct.list_in_flight = Some(flight),
            Err(TryRecvError::Closed) => {
                s.shell.direct.list_error = true;
                changed = true;
            }
        }
    }

    // 3. Drain completed thread detail fetch.
    if let Some(flight) = s.shell.direct.thread_in_flight.take() {
        match flight.rx.try_recv() {
            Ok(Ok(thread)) if flight.generation == generation => {
                s.shell.direct.apply_thread(thread);
                s.shell.direct.thread_error = None;
                changed = true;
            }
            Ok(Err(err)) if flight.generation == generation => {
                if err == Error::Unauthorized
                    && let Some(backend) = current.as_ref()
                {
                    crate::shell::handle_unauthorized(s, backend);
                }
                if err == Error::NotFound {
                    s.shell.direct.details.remove(&flight.thread_id);
                    s.shell.direct.threads.retain(|t| t.id != flight.thread_id);
                    s.shell.direct.list_dirty = true;
                }
                s.shell.direct.thread_error = Some(flight.thread_id);
                changed = true;
            }
            Ok(_) => {}
            Err(TryRecvError::Empty) => s.shell.direct.thread_in_flight = Some(flight),
            Err(TryRecvError::Closed) => {
                s.shell.direct.thread_error = Some(flight.thread_id);
                changed = true;
            }
        }
    }

    // 4. Drain completed per-thread reply mutations.
    let pending_sends = std::mem::take(&mut s.shell.direct.send_in_flight);
    for (tid, flight) in pending_sends {
        match flight.rx.try_recv() {
            Ok(Ok(resp)) if flight.generation == generation => {
                let delivered = resp
                    .message
                    .delivery
                    .as_ref()
                    .is_none_or(|d| d.status != DeliveryStatus::Failed);
                if flight.draft_text.is_some() {
                    let matched_draft = s
                        .shell
                        .direct
                        .pending_retry_client_id
                        .get(&tid)
                        .is_some_and(|pending| {
                            pending.client_message_id == flight.client_message_id
                        });
                    if matched_draft
                        && let Some(pending) = s.shell.direct.pending_retry_client_id.remove(&tid)
                    {
                        if let Some(draft) = s.shell.direct.drafts.get_mut(&tid) {
                            super::clear_sent(draft, &pending);
                        }
                        s.shell
                            .direct
                            .files
                            .clear_sent(&tid, &pending.client_message_id);
                    }
                }
                if delivered {
                    if let Some(ref ckey) = flight.choice_key
                        && s.shell
                            .direct
                            .pending_choice_client_id
                            .get(ckey)
                            .is_some_and(|cid| cid == &flight.client_message_id)
                    {
                        s.shell.direct.pending_choice_client_id.remove(ckey);
                    }
                    s.shell
                        .direct
                        .pending_choice_client_id
                        .retain(|_, cid| cid != &flight.client_message_id);
                    s.shell
                        .direct
                        .pending_retry_client_id
                        .retain(|_, pending| pending.client_message_id != flight.client_message_id);
                }
                s.shell.direct.apply_thread(resp.thread);
                if !delivered {
                    s.shell.direct.send_error = Some((tid, "direct.error.send"));
                } else if s
                    .shell
                    .direct
                    .send_error
                    .as_ref()
                    .is_some_and(|(id, _)| id == &tid)
                {
                    s.shell.direct.send_error = None;
                }
                changed = true;
            }
            Ok(Err(err)) if flight.generation == generation => {
                if let Some(sent) = flight.spoken {
                    super::talk::keep_unsent(s, &tid, sent);
                }
                if err == Error::Unauthorized
                    && let Some(backend) = current.as_ref()
                {
                    crate::shell::handle_unauthorized(s, backend);
                } else if err == Error::Conflict {
                    s.shell
                        .direct
                        .pending_retry_client_id
                        .retain(|_, pending| pending.client_message_id != flight.client_message_id);
                    s.shell
                        .direct
                        .pending_choice_client_id
                        .retain(|_, cid| cid != &flight.client_message_id);
                    // The server holds another payload under this ID.
                    s.shell.direct.files.forget_sent(&flight.client_message_id);
                    if active_backend(s).is_some() {
                        if matches!(&s.shell.direct.view, View::Thread(active) if active == &tid) {
                            s.shell.direct.thread_dirty = Some(tid.clone());
                        } else {
                            s.shell.direct.list_dirty = true;
                        }
                    }
                }
                s.shell.direct.send_error = Some((tid.clone(), "direct.error.send"));
                s.shell.direct.reconcile_pending_with_cached_thread(&tid);
                changed = true;
            }
            Ok(_) => {}
            Err(TryRecvError::Empty) => {
                s.shell.direct.send_in_flight.insert(tid, flight);
            }
            Err(TryRecvError::Closed) => {
                if let Some(sent) = flight.spoken {
                    super::talk::keep_unsent(s, &tid, sent);
                }
                s.shell.direct.send_error = Some((tid.clone(), "direct.error.send"));
                s.shell.direct.reconcile_pending_with_cached_thread(&tid);
                changed = true;
            }
        }
    }

    changed |= super::talk::poll(s, tx);
    changed |= super::forms::poll(s, current.as_ref());

    // 5. Drain completed mark_read mutation (fenced so an older response never clobbers newer messages).
    if let Some(flight) = s.shell.direct.read_in_flight.take() {
        match flight.rx.try_recv() {
            Ok(Ok(thread)) if flight.generation == generation => {
                let current_rev = s
                    .shell
                    .direct
                    .thread_revisions
                    .get(&flight.thread_id)
                    .copied()
                    .unwrap_or(0);
                let fresh = current_rev == flight.revision
                    && s.shell
                        .direct
                        .details
                        .get(&flight.thread_id)
                        .is_none_or(|c| {
                            thread.messages.len() >= c.messages.len()
                                && thread.updated_at >= c.updated_at
                        });
                if fresh {
                    s.shell.direct.apply_thread(thread);
                } else if matches!(
                    &s.shell.direct.view,
                    View::Thread(active) if active == &flight.thread_id
                ) {
                    s.shell.direct.thread_dirty = Some(flight.thread_id);
                } else {
                    s.shell.direct.list_dirty = true;
                }
                changed = true;
            }
            Ok(Err(err)) if flight.generation == generation => {
                if err == Error::Unauthorized
                    && let Some(backend) = current.as_ref()
                {
                    crate::shell::handle_unauthorized(s, backend);
                }
                match err {
                    Error::NotFound => {
                        s.shell.direct.details.remove(&flight.thread_id);
                        s.shell.direct.threads.retain(|t| t.id != flight.thread_id);
                        s.shell.direct.list_dirty = true;
                        if matches!(
                            &s.shell.direct.view,
                            View::Thread(active) if active == &flight.thread_id
                        ) {
                            s.shell.direct.thread_error = Some(flight.thread_id);
                        }
                    }
                    Error::Invalid => {
                        s.shell.direct.list_dirty = true;
                        if matches!(
                            &s.shell.direct.view,
                            View::Thread(active) if active == &flight.thread_id
                        ) {
                            s.shell.direct.thread_dirty = Some(flight.thread_id);
                        }
                    }
                    _ => {}
                }
                changed = true;
            }
            Ok(_) => {}
            Err(TryRecvError::Empty) => {
                s.shell.direct.read_in_flight = Some(flight);
            }
            Err(TryRecvError::Closed) => {}
        }
    }

    // 5b. Drain settled Web Push notification click route tokens BEFORE list/thread dispatch
    //     so uncached Direct threads start loading on the same poll() tick.
    let auth_blocked = s
        .screen
        .launcher()
        .is_some_and(|l| l.authentication_required);
    let push_ready = !auth_blocked && {
        #[cfg(target_arch = "wasm32")]
        {
            !crate::platform::pairing::required(s)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            true
        }
    };
    if let Some((req_gen, rx)) = s.shell.direct.push_route_in_flight.take() {
        match rx.try_recv() {
            Ok(Ok(Some(target))) if req_gen == generation && push_ready => {
                open_from_push(s, target, tx);
                changed = true;
            }
            Ok(Ok(None)) if req_gen == generation => {}
            Ok(Err(push::Error::Unauthorized)) if req_gen == generation => {
                if let Some(backend) = current.as_ref() {
                    crate::shell::handle_unauthorized(s, backend);
                }
            }
            Ok(_) => {}
            Err(TryRecvError::Empty) => {
                s.shell.direct.push_route_in_flight = Some((req_gen, rx));
            }
            Err(TryRecvError::Closed) => {}
        }
    }

    if push_ready {
        changed |= super::push_conversation::follow(s, tx);
    }
    changed |= super::alerts::poll_taps(s, current.as_ref().filter(|_| push_ready), tx);

    // 6. Start coalesced list fetch when dirty and idle, routed through `platform::reads`.
    if s.shell.direct.list_dirty
        && s.shell.direct.list_in_flight.is_none()
        && let Some(backend) = current.clone()
    {
        s.shell.direct.list_dirty = false;
        let wake = s.wake.clone();
        let reads = s.reads.clone();
        let visible = s.shell.direct.opened;
        let (out, rx) = bounded(1);
        let (cancel_tx, cancel_rx) = bounded(1);
        s.shell.direct.list_in_flight = Some(InFlightList {
            generation,
            rx,
            _cancel: cancel_tx,
        });
        platform::spawn(async move {
            let Some(_permit) = (if visible {
                reads.visible(&cancel_rx).await
            } else {
                reads.background(&cancel_rx).await
            }) else {
                return;
            };
            let Some(res) =
                platform::reads::cancellable(&cancel_rx, direct::list_threads(&backend)).await
            else {
                return;
            };
            let _ = out.send(res).await;
            wake();
        });
    }

    // 7. Start coalesced thread detail fetch when open on a thread and dirty, cancelling any
    //    superseded in-flight fetch for another thread so B never waits behind A.
    if s.shell.direct.opened
        && let Some(ref dirty_tid) = s.shell.direct.thread_dirty
        && s.shell
            .direct
            .thread_in_flight
            .as_ref()
            .is_some_and(|flight| &flight.thread_id != dirty_tid)
    {
        s.shell.direct.thread_in_flight = None;
    }
    if s.shell.direct.opened
        && s.shell.direct.thread_in_flight.is_none()
        && let Some(backend) = current.clone()
        && let Some(tid) = s.shell.direct.thread_dirty.take()
    {
        let wake = s.wake.clone();
        let reads = s.reads.clone();
        let (out, rx) = bounded(1);
        let (cancel_tx, cancel_rx) = bounded(1);
        let req_tid = tid.clone();
        s.shell.direct.thread_in_flight = Some(InFlightThread {
            generation,
            thread_id: tid,
            rx,
            _cancel: cancel_tx,
        });
        platform::spawn(async move {
            let Some(_permit) = reads.visible(&cancel_rx).await else {
                return;
            };
            let Some(res) =
                platform::reads::cancellable(&cancel_rx, direct::get_thread(&backend, &req_tid))
                    .await
            else {
                return;
            };
            let _ = out.send(res).await;
            wake();
        });
    }

    // 8. Mark read strictly up to the last message actually displayed in Thread view.
    if s.shell.direct.opened
        && s.shell.direct.read_in_flight.is_none()
        && let View::Thread(active_tid) = &s.shell.direct.view
        && let Some((rendered_tid, displayed_mid)) =
            s.shell.direct.rendered_last_message.borrow().clone()
        && &rendered_tid == active_tid
        && let Some(thread) = s.shell.direct.details.get(active_tid)
        && needs_read_up_to(thread, &displayed_mid)
        && s.shell
            .direct
            .last_read_sent
            .get(active_tid)
            .is_none_or(|sent| sent != &displayed_mid)
        && let Some(backend) = current.clone()
    {
        let tid = active_tid.clone();
        let mid = displayed_mid.clone();
        let rev = s
            .shell
            .direct
            .thread_revisions
            .get(&tid)
            .copied()
            .unwrap_or(0);
        s.shell.direct.read_wake_sent.borrow_mut().take();
        s.shell
            .direct
            .last_read_sent
            .insert(tid.clone(), mid.clone());
        #[cfg(test)]
        {
            s.shell
                .direct
                .test_read_requests
                .push((tid.clone(), Some(mid.clone())));
        }
        let wake = s.wake.clone();
        let (out, rx) = bounded(1);
        let req_tid = tid.clone();
        let req_mid = mid.clone();
        s.shell.direct.read_in_flight = Some(InFlightRead {
            generation,
            thread_id: tid,
            revision: rev,
            rx,
        });
        platform::spawn(async move {
            let res = direct::mark_read(&backend, &req_tid, Some(&req_mid)).await;
            let _ = out.send(res).await;
            wake();
        });
    }

    // 9. Dispatch newly queued Web Push notification click route tokens after authentication.
    if push_ready
        && s.shell.direct.push_route_in_flight.is_none()
        && let Some(backend) = current
        && let Some(token) = s.shell.direct.pending_push_route.take()
    {
        let wake = s.wake.clone();
        let (out, rx) = bounded(1);
        s.shell.direct.push_route_in_flight = Some((generation, rx));
        platform::spawn(async move {
            let res = push::resolve_route(&backend, &token).await;
            let _ = out.send(res).await;
            wake();
        });
    }

    super::alerts::follow(s, changed);

    if changed {
        tx.instant();
    }
    changed
}

pub(super) fn latest_unanswered_agent_message(thread: &DirectThread) -> Option<&DirectMessage> {
    let idx = thread.messages.iter().rposition(|m| {
        m.sender == Sender::Agent
            && m.form.is_none()
            && matches!(m.kind, MessageKind::Question | MessageKind::Decision)
    })?;
    let answered = thread.messages[idx + 1..].iter().any(|m| {
        m.sender == Sender::User
            && m.delivery
                .as_ref()
                .is_some_and(|d| d.status == DeliveryStatus::Delivered)
    });
    (!answered).then(|| &thread.messages[idx])
}

pub(super) fn needs_read_up_to(thread: &DirectThread, displayed_mid: &str) -> bool {
    let Some(displayed_pos) = thread.messages.iter().position(|m| m.id == displayed_mid) else {
        return false;
    };
    let read_pos = thread
        .last_read_message_id
        .as_deref()
        .and_then(|id| thread.messages.iter().position(|m| m.id == id));
    if read_pos.is_some_and(|pos| pos >= displayed_pos) {
        return false;
    }
    let start = read_pos.map_or(0, |pos| pos + 1);
    thread.messages[start..=displayed_pos]
        .iter()
        .any(|m| m.sender == Sender::Agent)
}

pub(super) fn summary_from_thread(t: &DirectThread) -> DirectThreadSummary {
    DirectThreadSummary {
        id: t.id.clone(),
        target: t.target.clone(),
        title: t.title.clone(),
        label: t.label.clone(),
        unread_count: t.unread_count,
        needs_reply: t.needs_reply,
        last_read_message_id: t.last_read_message_id.clone(),
        created_at: t.created_at,
        updated_at: t.updated_at,
        message_count: t.messages.len(),
        last_message: t.messages.last().cloned(),
    }
}

pub(super) fn sort_summaries(threads: &mut [DirectThreadSummary]) {
    threads.sort_by(|a, b| {
        b.needs_reply
            .cmp(&a.needs_reply)
            .then_with(|| (b.unread_count > 0).cmp(&(a.unread_count > 0)))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub(super) fn now_epoch_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now().clamp(0.0, 9_007_199_254_740_991.0) as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }
}
