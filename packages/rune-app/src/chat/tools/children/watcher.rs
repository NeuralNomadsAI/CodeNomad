mod reconcile;
mod state;

use self::state::{PendingEvent, WatcherState};
use super::*;

impl Children {
    pub(super) fn start_entry(s: &mut State, ck: ChildKey, key: &str, lease: &Rc<()>) -> bool {
        let children = &mut s.transcript_display.children;
        #[cfg(test)]
        children
            .started_entries
            .push((ck.0.clone(), ck.1.clone(), key.to_owned()));
        let Some(backend) = children.backend.clone() else {
            return false;
        };
        let Some((dirty, settlement)) = backend.watch_child(&ck.1) else {
            return false;
        };
        let (out, result) = bounded(2);
        let (cancel, cancelled) = bounded(1);
        let (retry, retry_rx) = bounded(1);
        let (expected_parent, child) = ck.clone();
        let generation = children.next_generation();
        let watcher = Watcher {
            generation,
            settlement: settlement.clone(),
            #[cfg(test)]
            _fixture_watch: None,
            _cancel: cancel,
            retry,
            result,
        };
        children.register_watcher_entry(ck, key, lease, generation, watcher);
        let ctx = WatcherContext {
            backend,
            expected_parent,
            child,
            generation,
            settlement,
            dirty,
            retry_rx,
            out,
            wake: s.wake.clone(),
            reads: s.reads.clone(),
        };
        crate::platform::spawn(async move {
            run_watcher(cancelled, ctx).await;
        });
        true
    }

    fn register_watcher_entry(
        &mut self,
        ck: ChildKey,
        key: &str,
        lease: &Rc<()>,
        generation: u64,
        watcher: Watcher,
    ) {
        if let Some(entry) = self.entries.get_mut(&ck) {
            entry.cards.insert(key.into(), Rc::downgrade(lease));
            entry.watch = WatchState::Active(watcher);
            entry.generation = generation;
            entry.load_error = false;
            entry.settled = false;
            return;
        }
        self.evict_retained_entries();
        self.entries.insert(
            ck,
            Entry {
                cards: HashMap::from([(key.into(), Rc::downgrade(lease))]),
                watch: WatchState::Active(watcher),
                snapshot: Snapshot::default(),
                generation,
                load_error: false,
                settled: false,
            },
        );
    }

    fn evict_retained_entries(&mut self) {
        while self.entries.len() >= RETAINED_LIMIT {
            let evict = self
                .entries
                .iter()
                .find(|(_, e)| !matches!(e.watch, WatchState::Active(_)))
                .map(|(k, _)| k.clone());
            let Some(evict) = evict else {
                break;
            };
            self.entries.remove(&evict);
            self.evict_unwatched_cache(std::slice::from_ref(&evict.1));
        }
    }
}

struct WatcherContext {
    backend: Backend,
    expected_parent: Option<String>,
    child: String,
    generation: u64,
    settlement: Arc<codenomad_client::stream::ChildSettlement>,
    dirty: Receiver<()>,
    retry_rx: Receiver<()>,
    out: codenomad_client::Sender<ChildUpdate>,
    wake: codenomad_client::Wake,
    reads: crate::platform::reads::Reads,
}

async fn run_watcher(cancelled: Receiver<()>, ctx: WatcherContext) {
    crate::platform::reads::cancellable(&cancelled, run_watcher_loop(&cancelled, ctx)).await;
}

async fn run_watcher_loop(cancelled: &Receiver<()>, ctx: WatcherContext) {
    let mut state = WatcherState::default();
    loop {
        let rev_before = ctx.settlement.revocation_gen();
        if apply_pre_fetch_drain(&mut state, &ctx, rev_before)
            && !send_update(&ctx, ChildUpdate::Unverified).await
        {
            break;
        }
        let Some(fetched) = fetch_child_page(&ctx, cancelled).await else {
            break;
        };
        if ctx.settlement.revocation_gen() != rev_before {
            state.reset();
            if !send_update(&ctx, ChildUpdate::Unverified).await {
                break;
            }
            let _ = ctx.dirty.try_recv();
            continue;
        }
        let Some((update, flags)) = state.reconcile_fetch(fetched, ctx.generation, rev_before)
        else {
            continue;
        };
        if !send_update(&ctx, update).await {
            break;
        }
        if let Some(delay) = state.next_retry_delay() {
            sleep_and_clear_wakes(&ctx, delay).await;
            continue;
        }
        if state.should_emit_settled(flags) && !send_update(&ctx, ChildUpdate::Settled).await {
            break;
        }
        state.release_idle_page(flags);
        if !wait_wake(&ctx.dirty, &ctx.retry_rx).await {
            break;
        }
        sleep_and_clear_wakes(&ctx, Duration::from_millis(100)).await;
    }
}

fn apply_pre_fetch_drain(state: &mut WatcherState, ctx: &WatcherContext, rev_before: u64) -> bool {
    let drain = ctx.settlement.take();
    if drain.revoked {
        state.reset();
        return true;
    }
    for end in drain.calls {
        state.record_call_end(end.message, end.call, end.ended);
    }
    if drain.execution_ended {
        state.record_execution_ended(drain.execution_ended_at);
    }
    let mut live_changed = false;
    if drain.synthetic_dirty {
        live_changed = state.apply_drain_synthetics(drain.synthetics);
    }
    if !drain.events.is_empty() {
        let events = drain
            .events
            .into_iter()
            .map(|ev| PendingEvent::new(ev.message, ev.kind, ev.data, ev.at, ev.bytes));
        state.apply_drain_events(events, &mut live_changed);
    }
    if live_changed
        && let Some(update) = state.live_update(ctx.generation, rev_before)
        && ctx.out.try_send(update).is_ok()
    {
        (ctx.wake)();
    }
    false
}

async fn fetch_child_page(
    ctx: &WatcherContext,
    cancelled: &Receiver<()>,
) -> Option<codenomad_client::history::Result<Option<crate::history::Page>>> {
    let _slot = ctx.reads.background(cancelled).await?;
    let parent_id = ctx
        .expected_parent
        .as_deref()
        .unwrap_or(&ctx.backend.session);
    Some(ctx.backend.child_page_under(&ctx.child, parent_id).await)
}

async fn send_update(ctx: &WatcherContext, update: ChildUpdate) -> bool {
    if ctx.out.send(update).await.is_err() {
        return false;
    }
    (ctx.wake)();
    true
}

async fn sleep_and_clear_wakes(ctx: &WatcherContext, delay: Duration) {
    runtime::sleep(delay).await;
    let _ = ctx.dirty.try_recv();
    let _ = ctx.retry_rx.try_recv();
}

async fn wait_wake(dirty: &Receiver<()>, retry: &Receiver<()>) -> bool {
    use std::{future::Future, task::Poll};
    let mut d = std::pin::pin!(dirty.recv());
    let mut r = std::pin::pin!(retry.recv());
    std::future::poll_fn(|cx| {
        if let Poll::Ready(res) = d.as_mut().poll(cx) {
            return Poll::Ready(res.is_ok());
        }
        if let Poll::Ready(res) = r.as_mut().poll(cx) {
            return Poll::Ready(res.is_ok());
        }
        Poll::Pending
    })
    .await
}
